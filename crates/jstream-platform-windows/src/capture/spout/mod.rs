//! Spout2 receiving (ADR-0317): another program's video, shared as a D3D11 texture.
//!
//! Spout is a protocol, not a library a receiver must link: a sender publishes its name
//! in a shared-memory list, its texture's legacy DXGI share handle and size in a small
//! shared-memory block named after it, and orders access to the texture with a named
//! mutex (or the texture's keyed mutex). This module reads those layouts; the receiver
//! (`receiver.rs`, Windows only) opens the objects. Both are written from Spout's
//! description of its shared memory (Spout2 is BSD-2), with no Spout code or library.
//!
//! The layouts, as Spout 2.007 writes them:
//! - **`SpoutSenderNames`**: a file mapping of 256-byte slots, each a NUL-terminated sender
//!   name in the system's ANSI code page, in order, up to the first empty slot. Its size
//!   is the registry's `MaxSenders` (64 by default, 10 in older versions) times 256, so
//!   the receiver reads the whole mapping rather than assuming a count. Named mutex
//!   `SpoutSenderNames_mutex` orders its writes.
//! - **`ActiveSenderName`**: one 256-byte slot, the sender a receiver that names none takes.
//! - **`<sender>`**: the sender's `SharedTextureInfo`, 280 bytes of little-endian `u32`s:
//!   share handle, width, height, format (a `DXGI_FORMAT`, or 0 or a `D3DFORMAT` from a
//!   DirectX 9 sender), usage, a 256-byte description and a partner ID. Named mutex
//!   `<sender>_mutex` orders its writes. The share handle is a 32-bit legacy handle
//!   (`IDXGIResource::GetSharedHandle`), sign-extended to a pointer as `LongToHandle`
//!   does. A new handle means the sender made a new texture, as it does when it resizes.
//! - **`<sender>_SpoutAccessMutex`**: held by the sender while it writes the texture, and
//!   by a receiver while it copies it, unless the texture has a keyed mutex
//!   (`D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX`), which is then used with key 0 instead.
//! - **`<sender>_Count_Semaphore`**: a sender with frame counting on releases it once per
//!   frame, so its count is the sender's frame number; a receiver reads the count by
//!   taking the semaphore and releasing it again. A count that hasn't moved means no new
//!   frame. Senders without it (or with a count of 0) are copied on every poll.
//!
//! Platform-independent, so it is tested on every platform.

#[cfg(windows)]
mod receiver;

#[cfg(windows)]
pub(crate) use receiver::{SpoutStream, senders};

use jstream_platform::DeviceId;

/// The bytes of one slot of the sender list, and of the active sender's name.
pub(crate) const NAME_SLOT: usize = 256;

/// The bytes of a sender's `SharedTextureInfo` that the receiver reads: the five `u32`s
/// before the description.
pub(crate) const INFO_HEAD: usize = 20;

/// The prefix of a Spout target's ID: `spout:` and the sender's name.
const ID_PREFIX: &str = "spout:";

/// The sender names `list` holds: each slot's bytes up to its NUL, in order, up to the
/// first empty slot. A slot with no NUL is malformed and ends the list, as Spout reads it.
pub(crate) fn names(list: &[u8]) -> Vec<&[u8]> {
    let mut names = Vec::new();
    for slot in list.chunks_exact(NAME_SLOT) {
        match slot.iter().position(|&b| b == 0) {
            Some(0) | None => break,
            Some(end) => names.push(&slot[..end]),
        }
    }
    names
}

/// The name in one 256-byte slot (the active sender's), or `None` when it is empty or
/// has no NUL.
pub(crate) fn slot_name(slot: &[u8]) -> Option<&[u8]> {
    names(slot.get(..NAME_SLOT)?).into_iter().next()
}

/// What a sender's shared memory says about its texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SenderInfo {
    /// The legacy share handle's 32 bits. 0 before the sender has a texture.
    pub(crate) handle: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// A `DXGI_FORMAT`, or 0 or a `D3DFORMAT` for a DirectX 9 sender.
    pub(crate) format: u32,
}

impl SenderInfo {
    /// Reads the head of a `SharedTextureInfo`, `None` when `bytes` is too short.
    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.get(..INFO_HEAD)?;
        let word = |i: usize| -> Option<u32> {
            let b = bytes.get(i * 4..i * 4 + 4)?;
            Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        Some(Self {
            handle: word(0)?,
            width: word(1)?,
            height: word(2)?,
            format: word(3)?,
        })
    }

    /// Whether the sender has a texture to receive yet.
    pub(crate) fn has_texture(&self) -> bool {
        self.handle != 0 && self.width > 0 && self.height > 0
    }

    /// The share handle as a pointer-sized value: the 32 bits sign-extended, as Spout's
    /// `LongToHandle` makes it.
    pub(crate) fn handle_value(&self) -> isize {
        // A legacy handle is 32 bits, sign-extended to a pointer.
        self.handle.cast_signed() as isize
    }
}

/// The 8-bit layout a shared texture's format copies as, `None` for a format the receiver
/// doesn't take (10-bit, 16-bit float, 32-bit float, or B8G8R8X8, whose typeless group no
/// slot is in).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layout {
    Bgra,
    Rgba,
}

impl Layout {
    /// The layout of a texture whose D3D11 format is `dxgi` (a `DXGI_FORMAT` value).
    pub(crate) fn of_dxgi(dxgi: u32) -> Option<Self> {
        match dxgi {
            // B8G8R8A8: TYPELESS, UNORM, UNORM_SRGB.
            87 | 90 | 91 => Some(Self::Bgra),
            // R8G8B8A8: TYPELESS, UNORM, UNORM_SRGB.
            27..=29 => Some(Self::Rgba),
            _ => None,
        }
    }
}

/// A Spout target's ID: `spout:` and the sender's name.
pub(crate) fn sender_id(name: &str) -> DeviceId {
    DeviceId::new(format!("{ID_PREFIX}{name}"))
}

/// The sender name a Spout target's ID holds, `None` for an ID that isn't one or names
/// no sender.
pub(crate) fn parse_sender_id(id: &DeviceId) -> Option<&str> {
    id.as_str()
        .strip_prefix(ID_PREFIX)
        .filter(|name| !name.is_empty() && name.len() < NAME_SLOT)
}

#[cfg(test)]
mod tests {
    use super::slot_name;
    use super::{INFO_HEAD, Layout, NAME_SLOT, SenderInfo, names, parse_sender_id, sender_id};

    fn list(entries: &[&[u8]], slots: usize) -> Vec<u8> {
        let mut buf = vec![0u8; slots * NAME_SLOT];
        for (i, name) in entries.iter().enumerate() {
            buf[i * NAME_SLOT..i * NAME_SLOT + name.len()].copy_from_slice(name);
        }
        buf
    }

    #[test]
    fn the_list_reads_up_to_its_first_empty_slot() {
        let buf = list(&[b"TouchDesigner", b"Resolume Arena"], 10);
        assert_eq!(
            names(&buf),
            vec![&b"TouchDesigner"[..], &b"Resolume Arena"[..]]
        );
        let mut gap = list(&[b"a", b"", b"c"], 4);
        gap[2 * NAME_SLOT] = b'c';
        assert_eq!(names(&gap), vec![&b"a"[..]]);
        assert!(names(&list(&[], 64)).is_empty());
        assert!(names(&[]).is_empty());
    }

    /// A full list has no empty slot after it, and a mapping of 64 slots holds 64 names.
    #[test]
    fn a_full_list_ends_at_the_mapping() {
        let entries: Vec<Vec<u8>> = (0..10).map(|i| format!("s{i}").into_bytes()).collect();
        let refs: Vec<&[u8]> = entries.iter().map(Vec::as_slice).collect();
        assert_eq!(names(&list(&refs, 10)).len(), 10);
        // A partial slot at the end is not read.
        let mut short = list(&refs, 10);
        short.extend_from_slice(b"partial\0");
        assert_eq!(names(&short).len(), 10);
    }

    #[test]
    fn a_slot_without_its_nul_ends_the_list() {
        let mut buf = list(&[b"ok"], 3);
        buf[NAME_SLOT..2 * NAME_SLOT].fill(b'x');
        assert_eq!(names(&buf), vec![&b"ok"[..]]);
        assert_eq!(slot_name(&buf[NAME_SLOT..]), None);
        assert_eq!(slot_name(&buf), Some(&b"ok"[..]));
        assert_eq!(slot_name(&buf[..10]), None);
    }

    #[test]
    fn the_info_head_is_five_little_endian_words() {
        let mut bytes = vec![0u8; 280];
        for (i, v) in [0x4000_0a42_u32, 1920, 1080, 87, 0].iter().enumerate() {
            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        let info = SenderInfo::read(&bytes).expect("long enough");
        assert_eq!(
            info,
            SenderInfo {
                handle: 0x4000_0a42,
                width: 1920,
                height: 1080,
                format: 87
            }
        );
        assert!(info.has_texture());
        assert_eq!(SenderInfo::read(&bytes[..INFO_HEAD - 1]), None);
        assert!(SenderInfo::read(&bytes[..INFO_HEAD]).is_some());
        let empty = SenderInfo::read(&[0; INFO_HEAD]).expect("long enough");
        assert!(!empty.has_texture());
    }

    /// A handle with its top bit set is sign-extended, as `LongToHandle` does.
    #[test]
    fn the_share_handle_is_sign_extended() {
        let info = |handle| SenderInfo {
            handle,
            width: 1,
            height: 1,
            format: 87,
        };
        assert_eq!(info(0x0000_1234).handle_value(), 0x1234);
        assert_eq!(info(0xC000_0042).handle_value(), -0x3fff_ffbe_isize);
    }

    #[test]
    fn only_8_bit_bgra_and_rgba_formats_are_taken() {
        for f in [87, 90, 91] {
            assert_eq!(Layout::of_dxgi(f), Some(Layout::Bgra), "{f}");
        }
        for f in [27, 28, 29] {
            assert_eq!(Layout::of_dxgi(f), Some(Layout::Rgba), "{f}");
        }
        // B8G8R8X8, R10G10B10A2, R16G16B16A16_FLOAT, R32G32B32A32_FLOAT, unknown.
        for f in [0, 2, 10, 24, 88, 92, 93] {
            assert_eq!(Layout::of_dxgi(f), None, "{f}");
        }
    }

    #[test]
    fn a_target_id_names_its_sender() {
        let id = sender_id("TouchDesigner");
        assert_eq!(id.as_str(), "spout:TouchDesigner");
        assert_eq!(parse_sender_id(&id), Some("TouchDesigner"));
        assert_eq!(
            parse_sender_id(&jstream_platform::DeviceId::new("spout:")),
            None
        );
        assert_eq!(
            parse_sender_id(&jstream_platform::DeviceId::new("hwnd:0x1")),
            None
        );
        let long = "x".repeat(NAME_SLOT);
        assert_eq!(parse_sender_id(&sender_id(&long)), None);
    }
}
