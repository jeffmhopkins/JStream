//! An `IStream` over an open file, so Media Foundation reads a file through a handle the
//! process was given instead of opening a path: a media-file host in an app container
//! can't open the person's files itself (`sandbox`). Reads are positional
//! (`FileExt::seek_read`), so each stream, clones included, keeps its own position over
//! the one shared handle. It is read-only: writes, resizing, commits and locks are refused.

use std::fs::File;
use std::os::windows::fs::FileExt as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_NOTIMPL, S_FALSE, S_OK, STG_E_ACCESSDENIED,
};
use windows::Win32::System::Com::{
    ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGTY_STREAM,
    STREAM_SEEK, STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::core::{HRESULT, Ref, implement};

/// A read-only stream over `file`, from its start.
pub(crate) fn file_stream(file: Arc<File>) -> IStream {
    FileStream {
        file,
        position: Mutex::new(0),
    }
    .into()
}

#[implement(IStream)]
struct FileStream {
    file: Arc<File>,
    position: Mutex<u64>,
}

impl FileStream {
    fn len(&self) -> windows::core::Result<u64> {
        self.file
            .metadata()
            .map(|meta| meta.len())
            .map_err(|_| E_FAIL.into())
    }
}

/// Runs a COM method body, turning a panic into `E_FAIL` (R-UNSAFE-005).
fn guarded<T>(body: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| Err(E_FAIL.into()))
}

impl ISequentialStream_Impl for FileStream_Impl {
    fn Read(&self, pv: *mut core::ffi::c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        catch_unwind(AssertUnwindSafe(|| {
            if pv.is_null() && cb > 0 {
                return E_INVALIDARG;
            }
            let mut position = self.position.lock().unwrap_or_else(PoisonError::into_inner);
            let mut done = 0usize;
            let want = cb as usize;
            let buffer: &mut [u8] = if want == 0 {
                &mut []
            } else {
                // SAFETY: COM's contract: `pv` points to `cb` writable bytes for the call.
                unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>(), want) }
            };
            while done < want {
                match self
                    .file
                    .seek_read(&mut buffer[done..], *position + done as u64)
                {
                    Ok(0) => break,
                    Ok(n) => done += n,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return E_FAIL,
                }
            }
            *position += done as u64;
            if !pcbread.is_null() {
                // SAFETY: a non-null `pcbread` points to a writable u32 (COM's contract).
                unsafe { *pcbread = u32::try_from(done).unwrap_or(u32::MAX) };
            }
            if done < want { S_FALSE } else { S_OK }
        }))
        .unwrap_or(E_FAIL)
    }

    fn Write(&self, _pv: *const core::ffi::c_void, _cb: u32, _pcbwritten: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for FileStream_Impl {
    fn Seek(
        &self,
        dlibmove: i64,
        dworigin: STREAM_SEEK,
        plibnewposition: *mut u64,
    ) -> windows::core::Result<()> {
        guarded(|| {
            let mut position = self.position.lock().unwrap_or_else(PoisonError::into_inner);
            let base = match dworigin {
                STREAM_SEEK_SET => 0,
                STREAM_SEEK_CUR => *position,
                STREAM_SEEK_END => self.len()?,
                _ => return Err(E_INVALIDARG.into()),
            };
            let to = base
                .checked_add_signed(dlibmove)
                .ok_or(windows::core::Error::from(E_INVALIDARG))?;
            *position = to;
            if !plibnewposition.is_null() {
                // SAFETY: a non-null out pointer is writable (COM's contract).
                unsafe { *plibnewposition = to };
            }
            Ok(())
        })
    }

    fn SetSize(&self, _libnewsize: u64) -> windows::core::Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(
        &self,
        _pstm: Ref<'_, IStream>,
        _cb: u64,
        _pcbread: *mut u64,
        _pcbwritten: *mut u64,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _grfcommitflags: &STGC) -> windows::core::Result<()> {
        Ok(())
    }

    fn Revert(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn LockRegion(
        &self,
        _liboffset: u64,
        _cb: u64,
        _dwlocktype: &LOCKTYPE,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(
        &self,
        _liboffset: u64,
        _cb: u64,
        _dwlocktype: u32,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Stat(&self, pstatstg: *mut STATSTG, _grfstatflag: &STATFLAG) -> windows::core::Result<()> {
        guarded(|| {
            if pstatstg.is_null() {
                return Err(E_INVALIDARG.into());
            }
            let stat = STATSTG {
                r#type: STGTY_STREAM.0.cast_unsigned(),
                cbSize: self.len()?,
                ..STATSTG::default()
            };
            // SAFETY: `pstatstg` is non-null and writable (COM's contract). No name is
            // given, so the caller has nothing to free.
            unsafe { pstatstg.write(stat) };
            Ok(())
        })
    }

    fn Clone(&self) -> windows::core::Result<IStream> {
        guarded(|| {
            let position = *self.position.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(FileStream {
                file: Arc::clone(&self.file),
                position: Mutex::new(position),
            }
            .into())
        })
    }
}
