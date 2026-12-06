//! Paired devices and the pairing code.
//!
//! - **The pairing code.** `pairing.start` draws one: 40 random bits written as 8
//!   characters of Crockford's base32 alphabet, shown `XXXX-XXXX`. One is open at a time,
//!   and a new one replaces it. It is open for [`CODE_LIFETIME`], is used once, and is
//!   void after [`MAX_WRONG_ATTEMPTS`] wrong attempts. Only its BLAKE3 digest is kept, and
//!   a presented code is compared digest to digest, as the control token is.
//! - **Attempts from the network** count toward the same five: a code
//!   is void after [`MAX_WRONG_ATTEMPTS`] wrong attempts from either listener together,
//!   as pairing sets. So a peer on the network can void the host's open code, and the
//!   host starts pairing again; it can't get more guesses at a code than that.
//! - **Device tokens.** A right code gets a new 256-bit token, written as 64 hex digits
//!   like the control token. The server keeps only its BLAKE3 digest, with the device's
//!   ID, its name, when it paired, when its token was issued and when it was last
//!   presented. A token unused for [`LAPSE`] lapses and its device is dropped.
//! - **Token lifetime.** A token expires [`TOKEN_LIFETIME`] after it was issued, used or
//!   not, and its device is dropped then too, so a token read years later from recorded
//!   traffic opens nothing. A device keeps working by trading its token for a new one
//!   ([`Devices::refresh`]) once it is [`ROTATE_AFTER`] old; a browser's is traded for it
//!   ([`Devices::admit_cookie`]). The traded token stays valid beside its successor until
//!   the successor is first presented, and [`PREVIOUS_GRACE`] after that, so requests
//!   already on their way, or a device that never got the answer, are not locked out;
//!   never past its own expiry. A device read from a file that has no issue time for its
//!   token is taken to have been issued it when the file was read.
//! - **The browser cookie**. A device token held as the
//!   `__Host-jstream_device` cookie is admitted through [`Devices::admit_cookie`], which
//!   also says when to re-set the cookie with a fresh `Max-Age`: on a use that renews
//!   the lapse, at most once every [`COOKIE_RENEW_EVERY`]. That re-set carries a new token
//!   once the presented one is [`ROTATE_AFTER`] old, or is the one already traded. When
//!   the cookie was last set is kept in memory only; a device read from the file is taken
//!   to have had it set at its last use.
//! - **The device file.** With `ServerConfig::device_file` the devices are kept in that
//!   file, user-only like the token file (mode 0600 on Unix; on Windows a protected DACL
//!   for SYSTEM and the user, #344), rewritten whole through a temporary file on every
//!   change. It holds
//!   digests, never tokens. Without it they live in memory and are gone when the server
//!   stops.
//! - **Revocation.** Each open connection a device token admitted watches its device;
//!   revoking it, its lapse or its token's expiry signals the watch, and the connection
//!   closes. Trading the token closes nothing.
//!
//! Nothing here logs a code or a token (R-SEC-001): the log lines carry device IDs and
//! names only.

use crate::error::ServerError;
use jstream_protocol::{DeviceId, DeviceInfo};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
#[cfg(not(windows))]
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

/// How long a pairing code stays open.
pub(crate) const CODE_LIFETIME: Duration = Duration::from_secs(120);

/// How many wrong codes void the open one.
pub(crate) const MAX_WRONG_ATTEMPTS: u32 = 5;

/// How long a device token may go unused before it lapses: 30 days, in seconds.
pub(crate) const LAPSE: u64 = 30 * 24 * 3600;

/// How long a device token lives after it was issued, however often it is used: 90 days,
/// in seconds.
pub(crate) const TOKEN_LIFETIME: u64 = 90 * 24 * 3600;

/// How old a device token gets before it should be traded for a new one: 7 days, in
/// seconds.
pub(crate) const ROTATE_AFTER: u64 = 7 * 24 * 3600;

/// How long a traded token stays valid after its successor was first presented, in
/// seconds.
pub(crate) const PREVIOUS_GRACE: u64 = 120;

/// How stale a device's stored `last_used_at` may get before a use rewrites the file, in
/// seconds. Recording every use would rewrite it on every request.
const TOUCH_EVERY: u64 = 3600;

/// How long after the cookie was last set a use that renews the lapse re-sets it, in
/// seconds: once a day.
pub(crate) const COOKIE_RENEW_EVERY: u64 = 24 * 3600;

/// The longest device name accepted, in characters.
pub(crate) const MAX_NAME_CHARS: usize = 64;

/// Random bytes in a device token: 256 bits.
const TOKEN_BYTES: usize = 32;

/// Crockford's base32 alphabet: digits and letters without I, L, O and U.
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The device file's format version.
const FILE_VERSION: u64 = 1;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The current time, both ways the store needs it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Now {
    /// Seconds since the Unix epoch, for what is stored.
    pub(crate) unix: u64,
    /// The monotonic clock, for the pairing code's deadline.
    pub(crate) instant: Instant,
}

impl Now {
    pub(crate) fn current() -> Now {
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        Now {
            unix,
            instant: Instant::now(),
        }
    }
}

/// One paired device.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Device {
    name: String,
    /// The digest of its token.
    digest: blake3::Hash,
    /// When its token was issued.
    issued_at: u64,
    /// The token it traded for this one, while that is still valid.
    previous: Option<Previous>,
    paired_at: u64,
    last_used_at: u64,
    /// When its cookie was last set or re-set, as far as this run of the server knows.
    /// Not stored in the file.
    cookie_set_at: u64,
}

impl Device {
    /// Whether its token lapsed unused or expired: the device is dropped.
    fn gone(&self, now: u64) -> bool {
        now.saturating_sub(self.last_used_at) >= LAPSE || expired(self.issued_at, now)
    }
}

/// A device's traded token.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Previous {
    digest: blake3::Hash,
    issued_at: u64,
    /// When it stops working: set once its successor is first presented.
    until: Option<u64>,
}

impl Previous {
    fn valid(&self, now: u64) -> bool {
        !expired(self.issued_at, now) && self.until.is_none_or(|until| now < until)
    }
}

/// Whether a token issued at `issued_at` has expired at `now`.
fn expired(issued_at: u64, now: u64) -> bool {
    now.saturating_sub(issued_at) >= TOKEN_LIFETIME
}

/// When a token issued at `issued_at` expires, and when its holder should trade it.
pub(crate) fn token_schedule(issued_at: u64) -> (u64, u64) {
    (issued_at + TOKEN_LIFETIME, issued_at + ROTATE_AFTER)
}

/// What the answer to a request the device cookie admitted sets the cookie to.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum CookieUpdate {
    /// Nothing: the cookie stays as it is.
    Keep,
    /// The presented token again, with a fresh `Max-Age`.
    Renew,
    /// A new token, which replaced the presented one.
    Rotated(String),
}

impl std::fmt::Debug for CookieUpdate {
    /// Never the token (R-SEC-001).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CookieUpdate::Keep => "Keep",
            CookieUpdate::Renew => "Renew",
            CookieUpdate::Rotated(_) => "Rotated(..)",
        })
    }
}

/// Which of a device's tokens was presented.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Presented {
    Current,
    Previous,
}

/// Why [`Devices::refresh`] issued no token.
#[derive(Debug)]
pub(crate) enum RefreshError {
    /// The device is no longer paired.
    Gone,
    /// The OS's random source failed.
    Random(getrandom::Error),
    /// The device file could not be written; the old token still works.
    Store(io::Error),
}

/// The open pairing code.
struct Pairing {
    /// The digest of the code, normalized (8 symbols, no dash).
    digest: blake3::Hash,
    expires: Instant,
    /// Wrong attempts, from either listener.
    wrong: u32,
}

/// Why `pair` refused.
#[derive(Debug)]
pub(crate) enum PairError {
    /// No code is open: none was started, it expired, was used, or was voided.
    NoCode,
    /// The code is wrong. `voided` when this attempt used up the last one.
    Wrong { voided: bool },
    /// The OS's random source failed.
    Random(getrandom::Error),
    /// The device file could not be written; nothing was paired.
    Store(io::Error),
}

#[derive(Default)]
struct State {
    devices: BTreeMap<DeviceId, Device>,
    pairing: Option<Pairing>,
    /// One watch per device that has open connections; signalled when it is revoked,
    /// lapses or expires.
    watches: HashMap<DeviceId, watch::Sender<bool>>,
}

impl State {
    /// Drops the devices whose tokens lapsed or expired, closing their connections, and
    /// forgets traded tokens that stopped working. Whether anything was.
    fn drop_lapsed(&mut self, now: u64) -> bool {
        let gone: Vec<DeviceId> = self
            .devices
            .iter()
            .filter(|(_, device)| device.gone(now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &gone {
            if let Some(device) = self.devices.remove(id) {
                if expired(device.issued_at, now) {
                    tracing::info!(device_id = %id, "device dropped: its token expired");
                } else {
                    tracing::info!(device_id = %id, "device dropped: its token was unused for 30 days");
                }
            }
            self.signal(id);
        }
        let mut forgot = false;
        for device in self.devices.values_mut() {
            if device
                .previous
                .as_ref()
                .is_some_and(|previous| !previous.valid(now))
            {
                device.previous = None;
                forgot = true;
            }
        }
        !gone.is_empty() || forgot
    }

    fn signal(&mut self, id: &DeviceId) {
        if let Some(watch) = self.watches.remove(id) {
            watch.send_replace(true);
        }
    }
}

/// The paired devices and the open pairing code, shared by every connection.
pub(crate) struct Devices {
    file: Option<PathBuf>,
    state: Mutex<State>,
}

impl Devices {
    /// The devices kept in `file`, read now (a missing file means none), or kept in
    /// memory only without one.
    /// A device whose token has no issue time in the file is given the current time, and
    /// the file is rewritten with it.
    pub(crate) fn load(file: Option<PathBuf>) -> Result<Devices, ServerError> {
        Devices::load_at(file, Now::current().unix)
    }

    fn load_at(file: Option<PathBuf>, now: u64) -> Result<Devices, ServerError> {
        let mut state = State::default();
        let mut undated = false;
        if let Some(path) = &file {
            (state.devices, undated) =
                read_file(path, now).map_err(|reason| ServerError::DeviceFile {
                    path: path.clone(),
                    reason,
                })?;
        }
        let devices = Devices {
            file,
            state: Mutex::new(state),
        };
        if undated && let Err(error) = devices.save(&lock(&devices.state)) {
            tracing::warn!(error = %error, "could not date the device tokens in the device file");
        }
        Ok(devices)
    }

    /// Opens a new pairing code, replacing any open one, and returns it as `XXXX-XXXX`.
    pub(crate) fn start_pairing(&self, now: Now) -> Result<String, getrandom::Error> {
        let mut bytes = [0u8; 5];
        getrandom::fill(&mut bytes)?;
        let bits = bytes.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b));
        let symbols: String = (0..8)
            .rev()
            .map(|i| char::from(CROCKFORD[((bits >> (i * 5)) & 31) as usize]))
            .collect();
        lock(&self.state).pairing = Some(Pairing {
            digest: blake3::hash(symbols.as_bytes()),
            expires: now.instant + CODE_LIFETIME,
            wrong: 0,
        });
        Ok(format!("{}-{}", &symbols[..4], &symbols[4..]))
    }

    /// Whether a pairing code is open now.
    pub(crate) fn pairing_open(&self, now: Now) -> bool {
        let mut state = lock(&self.state);
        open_pairing(&mut state, now).is_some()
    }

    /// Pairs a device named `name` (already checked) if `code` is the open code, and
    /// returns its ID and its new token. The code is used up by a right attempt and
    /// voided by the last wrong one.
    pub(crate) fn pair(
        &self,
        code: &str,
        name: &str,
        now: Now,
    ) -> Result<(DeviceId, String), PairError> {
        let mut state = lock(&self.state);
        let pairing = open_pairing(&mut state, now).ok_or(PairError::NoCode)?;
        let right = normalize(code).is_some_and(|c| blake3::hash(c.as_bytes()) == pairing.digest);
        if !right {
            pairing.wrong += 1;
            let voided = pairing.wrong >= MAX_WRONG_ATTEMPTS;
            if voided {
                state.pairing = None;
                tracing::warn!("pairing code voided after 5 wrong attempts");
            }
            return Err(PairError::Wrong { voided });
        }
        state.pairing = None;
        self.mint(&mut state, name, now)
    }

    /// Pairs a device named `name` (already checked) that the person allowed when it
    /// asked, with no code, and returns its ID and its new token. An open
    /// code stays open.
    pub(crate) fn add(&self, name: &str, now: Now) -> Result<(DeviceId, String), PairError> {
        let mut state = lock(&self.state);
        self.mint(&mut state, name, now)
    }

    /// Draws a new device's ID and token, keeps it, and saves the file.
    fn mint(
        &self,
        state: &mut State,
        name: &str,
        now: Now,
    ) -> Result<(DeviceId, String), PairError> {
        let token = draw_token().map_err(PairError::Random)?;
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(PairError::Random)?;
        let id = DeviceId::new(format!("dev_{}", hex(&bytes)));
        state.drop_lapsed(now.unix);
        state.devices.insert(
            id.clone(),
            Device {
                name: name.to_owned(),
                digest: blake3::hash(token.as_bytes()),
                issued_at: now.unix,
                previous: None,
                paired_at: now.unix,
                last_used_at: now.unix,
                cookie_set_at: now.unix,
            },
        );
        if let Err(error) = self.save(state) {
            state.devices.remove(&id);
            return Err(PairError::Store(error));
        }
        tracing::info!(device_id = %id, name, "device paired");
        Ok((id, token))
    }

    /// The device whose token `presented` is, with its name, marking it used now. The
    /// presented value is hashed and compared digest to digest with every device's
    /// tokens, so the compare reveals nothing about any token. A device's traded token
    /// admits it while it is still valid.
    pub(crate) fn admit(&self, presented: &[u8], now: u64) -> Option<(DeviceId, String)> {
        self.admit_as(presented, now, false)
            .map(|(id, name, _)| (id, name))
    }

    /// [`admit`](Devices::admit) for a token presented as the browser cookie, and what to
    /// set the cookie to: [`CookieUpdate::Renew`] when this use renewed the lapse and the
    /// cookie was last set at least [`COOKIE_RENEW_EVERY`] ago, [`CookieUpdate::Rotated`]
    /// instead when the presented token is also [`ROTATE_AFTER`] old or already traded.
    /// A rotation the file can't record is not made, and the cookie is only renewed.
    pub(crate) fn admit_cookie(
        &self,
        presented: &[u8],
        now: u64,
    ) -> Option<(DeviceId, String, CookieUpdate)> {
        self.admit_as(presented, now, true)
    }

    fn admit_as(
        &self,
        presented: &[u8],
        now: u64,
        cookie: bool,
    ) -> Option<(DeviceId, String, CookieUpdate)> {
        let digest = blake3::hash(presented);
        let mut state = lock(&self.state);
        let mut changed = state.drop_lapsed(now);
        let mut found = None;
        for (id, device) in &mut state.devices {
            let which = if device.digest == digest {
                // The successor is in use: the traded token's grace starts.
                if let Some(previous) = &mut device.previous
                    && previous.until.is_none()
                {
                    previous.until = Some(now + PREVIOUS_GRACE);
                    changed = true;
                }
                Presented::Current
            } else if device
                .previous
                .as_ref()
                .is_some_and(|previous| previous.digest == digest && previous.valid(now))
            {
                Presented::Previous
            } else {
                continue;
            };
            let mut update = CookieUpdate::Keep;
            if now.saturating_sub(device.last_used_at) >= TOUCH_EVERY {
                device.last_used_at = now;
                changed = true;
                if cookie && now.saturating_sub(device.cookie_set_at) >= COOKIE_RENEW_EVERY {
                    device.cookie_set_at = now;
                    let stale = which == Presented::Previous
                        || now.saturating_sub(device.issued_at) >= ROTATE_AFTER;
                    update = if stale {
                        CookieUpdate::Rotated(String::new())
                    } else {
                        CookieUpdate::Renew
                    };
                }
            }
            found = Some((id.clone(), device.name.clone(), update));
        }
        if let Some((id, _, update @ CookieUpdate::Rotated(_))) = &mut found {
            *update = match self.rotate(&mut state, id, now) {
                Ok(token) => CookieUpdate::Rotated(token),
                Err(error) => {
                    tracing::warn!(device_id = %id, ?error, "could not rotate a browser's device token");
                    CookieUpdate::Renew
                }
            };
        }
        if changed && let Err(error) = self.save(&state) {
            tracing::warn!(error = %error, "could not update the device file");
        }
        found
    }

    /// Trades `id`'s token for a new one, which it returns: the old one keeps working
    /// until the new one is first presented, and [`PREVIOUS_GRACE`] after that. A device
    /// that trades again before presenting the new one (it never got it) gets another new
    /// one in its place, and its oldest token stays the traded one.
    pub(crate) fn refresh(&self, id: &DeviceId, now: u64) -> Result<String, RefreshError> {
        let mut state = lock(&self.state);
        if state.drop_lapsed(now)
            && let Err(error) = self.save(&state)
        {
            tracing::warn!(error = %error, "could not update the device file");
        }
        self.rotate(&mut state, id, now)
    }

    /// Gives `id` a new token and saves the file; on failure nothing changes.
    fn rotate(&self, state: &mut State, id: &DeviceId, now: u64) -> Result<String, RefreshError> {
        let token = draw_token().map_err(RefreshError::Random)?;
        let device = state.devices.get_mut(id).ok_or(RefreshError::Gone)?;
        let before = device.clone();
        // Its successor was never presented, so the device still holds the traded token:
        // that one stays the traded one.
        let unclaimed = device
            .previous
            .as_ref()
            .is_some_and(|previous| previous.until.is_none());
        if !unclaimed {
            device.previous = Some(Previous {
                digest: device.digest,
                issued_at: device.issued_at,
                until: None,
            });
        }
        device.digest = blake3::hash(token.as_bytes());
        device.issued_at = now;
        if let Err(error) = self.save(state) {
            if let Some(device) = state.devices.get_mut(id) {
                *device = before;
            }
            return Err(RefreshError::Store(error));
        }
        tracing::info!(device_id = %id, "device token rotated");
        Ok(token)
    }

    /// Whether `id` is paired (and its token neither lapsed nor expired).
    pub(crate) fn contains(&self, id: &DeviceId, now: u64) -> bool {
        lock(&self.state)
            .devices
            .get(id)
            .is_some_and(|device| !device.gone(now))
    }

    /// A watch that turns `true` (or closes) when `id` is revoked, lapses or expires;
    /// `None` if it is not paired.
    pub(crate) fn watch(&self, id: &DeviceId) -> Option<watch::Receiver<bool>> {
        let mut state = lock(&self.state);
        if !state.devices.contains_key(id) {
            return None;
        }
        let watch = state
            .watches
            .entry(id.clone())
            .or_insert_with(|| watch::channel(false).0);
        Some(watch.subscribe())
    }

    /// The paired devices, ordered by ID.
    pub(crate) fn list(&self, now: u64) -> Vec<DeviceInfo> {
        let mut state = lock(&self.state);
        if state.drop_lapsed(now)
            && let Err(error) = self.save(&state)
        {
            tracing::warn!(error = %error, "could not update the device file");
        }
        state
            .devices
            .iter()
            .map(|(id, device)| DeviceInfo {
                device_id: id.clone(),
                name: device.name.clone(),
                paired_at: device.paired_at,
                last_used_at: device.last_used_at,
            })
            .collect()
    }

    /// Revokes `id`: its token stops working and its connections are told to close.
    /// `Ok(false)` if it was not paired. The device is revoked in memory even if the file
    /// can't be written, which is the error.
    pub(crate) fn revoke(&self, id: &DeviceId) -> io::Result<bool> {
        let mut state = lock(&self.state);
        if state.devices.remove(id).is_none() {
            return Ok(false);
        }
        state.signal(id);
        tracing::info!(device_id = %id, "device revoked");
        self.save(&state).map(|()| true)
    }

    /// Writes every device to the file, if there is one.
    fn save(&self, state: &State) -> io::Result<()> {
        match &self.file {
            Some(path) => write_file(path, &state.devices),
            None => Ok(()),
        }
    }
}

/// A new device token: [`TOKEN_BYTES`] random bytes as hex digits.
fn draw_token() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The open pairing code, after dropping one that expired.
fn open_pairing(state: &mut State, now: Now) -> Option<&mut Pairing> {
    if state
        .pairing
        .as_ref()
        .is_some_and(|pairing| now.instant >= pairing.expires)
    {
        state.pairing = None;
    }
    state.pairing.as_mut()
}

/// A typed code as its 8 symbols: dashes and spaces dropped, letters upper-cased, and
/// Crockford's look-alikes read as the digits they stand for (`O` as 0, `I` and `L` as
/// 1). `None` unless that leaves 8 symbols of the alphabet.
fn normalize(code: &str) -> Option<String> {
    let symbols: String = code
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    let valid = symbols.len() == 8 && symbols.bytes().all(|b| CROCKFORD.contains(&b));
    valid.then_some(symbols)
}

/// Checks a device name: trimmed, 1 to [`MAX_NAME_CHARS`] characters, none of them a
/// control character. The name is shown in `device.list` and the audit log.
pub(crate) fn check_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("the device name is empty");
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err("the device name is over 64 characters");
    }
    if name.chars().any(char::is_control) {
        return Err("the device name has a control character");
    }
    Ok(name)
}

/// Reads the device file: a missing one holds no devices. A file other users may access
/// is refused, as the token file is ([`read_private`]). Also whether any device's token
/// had no issue time, and was given `now`.
fn read_file(path: &Path, now: u64) -> Result<(BTreeMap<DeviceId, Device>, bool), String> {
    match read_private(path)? {
        Some(text) => parse_file(&text, now),
        None => Ok((BTreeMap::new(), false)),
    }
}

/// Reads a user-only file whole, `None` when there is none. A file other users may
/// access is refused, as the token file is: on Unix one group or others have any
/// permission on, on Windows one `jstream_platform_windows::check_private_file` refuses.
pub(crate) fn read_private(path: &Path) -> Result<Option<String>, String> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() {
        return Err("it is not a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "it is accessible to other users (mode {:o}); make it user-only (chmod 600)",
                mode & 0o777
            ));
        }
    }
    let mut file = fs::File::open(path).map_err(|error| error.to_string())?;
    #[cfg(windows)]
    jstream_platform_windows::check_private_file(&file)
        .map_err(|why| format!("it may be accessible to other users: {why}; make it user-only"))?;
    let mut text = String::new();
    io::Read::read_to_string(&mut file, &mut text).map_err(|error| error.to_string())?;
    Ok(Some(text))
}

fn parse_file(text: &str, now: u64) -> Result<(BTreeMap<DeviceId, Device>, bool), String> {
    let value: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if value.get("version").and_then(Value::as_u64) != Some(FILE_VERSION) {
        return Err(format!("it is not a version {FILE_VERSION} device file"));
    }
    let entries = value
        .get("devices")
        .and_then(Value::as_array)
        .ok_or("it has no `devices` list")?;
    let mut devices = BTreeMap::new();
    let mut undated = false;
    for (n, entry) in entries.iter().enumerate() {
        let text = |key: &str| entry.get(key).and_then(Value::as_str);
        let number = |key: &str| entry.get(key).and_then(Value::as_u64);
        let broken = || format!("device {n} is incomplete or malformed");
        let id = text("device_id").ok_or_else(broken)?;
        let digest = text("digest")
            .and_then(|hex| blake3::Hash::from_hex(hex).ok())
            .ok_or_else(broken)?;
        let last_used_at = number("last_used_at").ok_or_else(broken)?;
        let issued_at = match entry.get("issued_at") {
            None => {
                undated = true;
                now
            }
            Some(value) => value.as_u64().ok_or_else(broken)?,
        };
        let previous = match entry.get("previous") {
            None => None,
            Some(previous) => Some(Previous {
                digest: previous
                    .get("digest")
                    .and_then(Value::as_str)
                    .and_then(|hex| blake3::Hash::from_hex(hex).ok())
                    .ok_or_else(broken)?,
                issued_at: previous
                    .get("issued_at")
                    .and_then(Value::as_u64)
                    .ok_or_else(broken)?,
                until: match previous.get("until") {
                    None => None,
                    Some(until) => Some(until.as_u64().ok_or_else(broken)?),
                },
            }),
        };
        let device = Device {
            name: text("name").ok_or_else(broken)?.to_owned(),
            digest,
            issued_at,
            previous,
            paired_at: number("paired_at").ok_or_else(broken)?,
            last_used_at,
            cookie_set_at: last_used_at,
        };
        devices.insert(DeviceId::new(id), device);
    }
    Ok((devices, undated))
}

fn render_file(devices: &BTreeMap<DeviceId, Device>) -> String {
    let entries: Vec<Value> = devices
        .iter()
        .map(|(id, device)| {
            let mut entry = json!({
                "device_id": id.as_str(),
                "name": device.name,
                "digest": device.digest.to_hex().as_str(),
                "issued_at": device.issued_at,
                "paired_at": device.paired_at,
                "last_used_at": device.last_used_at,
            });
            if let Some(previous) = &device.previous {
                let mut traded = json!({
                    "digest": previous.digest.to_hex().as_str(),
                    "issued_at": previous.issued_at,
                });
                if let Some(until) = previous.until {
                    traded["until"] = json!(until);
                }
                entry["previous"] = traded;
            }
            entry
        })
        .collect();
    let mut text = json!({"version": FILE_VERSION, "devices": entries}).to_string();
    text.push('\n');
    text
}

/// Writes the device file whole ([`write_private`]).
fn write_file(path: &Path, devices: &BTreeMap<DeviceId, Device>) -> io::Result<()> {
    write_private(path, &render_file(devices))
}

/// Writes a user-only file whole: to `<path>.tmp`, created user-only, synced, then
/// renamed over `path`, so a crash leaves the old file or the new one.
pub(crate) fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // A temporary file left by a crash is ours to replace.
    match fs::remove_file(&tmp) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = create_private(&tmp).and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()
    });
    let renamed = written.and_then(|()| fs::rename(&tmp, path));
    if renamed.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    renamed
}

/// Opens a new user-only file at `path`, failing if anything is there: mode 0600 on
/// Unix, a protected DACL for SYSTEM and the user on Windows.
pub(crate) fn create_private(path: &Path) -> io::Result<fs::File> {
    #[cfg(windows)]
    return jstream_platform_windows::create_private_file(path);
    #[cfg(not(windows))]
    {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(path)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CODE_LIFETIME, COOKIE_RENEW_EVERY, CookieUpdate, Devices, LAPSE, MAX_WRONG_ATTEMPTS, Now,
        PREVIOUS_GRACE, PairError, ROTATE_AFTER, RefreshError, TOKEN_LIFETIME, TOUCH_EVERY,
        check_name, normalize,
    };
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    fn now() -> Now {
        Now::current()
    }

    fn later(now: Now, secs: u64) -> Now {
        Now {
            unix: now.unix + secs,
            instant: now.instant + Duration::from_secs(secs),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "jstream-server-devices-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("the scratch directory is created");
        dir
    }

    fn memory() -> Devices {
        Devices::load(None).expect("in memory")
    }

    #[test]
    fn codes_are_eight_crockford_symbols_and_typed_loosely() {
        let devices = memory();
        let code = devices.start_pairing(now()).expect("random");
        assert_eq!(code.len(), 9);
        assert_eq!(&code[4..5], "-");
        assert!(
            code.chars()
                .filter(|c| *c != '-')
                .all(|c| "0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(c)),
            "{code}"
        );
        assert_eq!(normalize("7k3m 9qxa").as_deref(), Some("7K3M9QXA"));
        assert_eq!(normalize("OIL0-0000").as_deref(), Some("01100000"));
        assert_eq!(normalize("7K3M-9QXU"), None, "U is not in the alphabet");
        assert_eq!(normalize("7K3M-9QX"), None, "too short");
    }

    #[test]
    fn a_right_code_pairs_once_and_its_token_admits() {
        let devices = memory();
        let t = now();
        assert!(matches!(
            devices.pair("0000-0000", "Tablet", t),
            Err(PairError::NoCode)
        ));
        let code = devices.start_pairing(t).expect("random");
        assert!(devices.pairing_open(t));
        let (id, token) = devices
            .pair(&code.to_lowercase(), "Tablet", t)
            .expect("paired");
        assert_eq!(token.len(), 64);
        assert!(!devices.pairing_open(t), "single-use");
        assert!(matches!(
            devices.pair(&code, "Again", t),
            Err(PairError::NoCode)
        ));
        assert_eq!(
            devices.admit(token.as_bytes(), t.unix),
            Some((id.clone(), "Tablet".to_owned()))
        );
        assert_eq!(devices.admit(b"not-the-token", t.unix), None);
        let listed = devices.list(t.unix);
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (&listed[0].device_id, listed[0].name.as_str()),
            (&id, "Tablet")
        );
    }

    #[test]
    fn a_new_start_replaces_the_open_code() {
        let devices = memory();
        let t = now();
        let first = devices.start_pairing(t).expect("random");
        let second = devices.start_pairing(t).expect("random");
        if first != second {
            assert!(matches!(
                devices.pair(&first, "Old", t),
                Err(PairError::Wrong { voided: false })
            ));
        }
        assert!(devices.pair(&second, "New", t).is_ok());
    }

    #[test]
    fn codes_expire_and_wrong_attempts_void_them() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let expired = later(t, CODE_LIFETIME.as_secs());
        assert!(!devices.pairing_open(expired));
        assert!(matches!(
            devices.pair(&code, "Late", expired),
            Err(PairError::NoCode)
        ));

        let code = devices.start_pairing(t).expect("random");
        // A code that differs from the open one in its last symbol.
        let wrong = if code.ends_with('0') {
            format!("{}1", &code[..8])
        } else {
            format!("{}0", &code[..8])
        };
        for attempt in 1..=MAX_WRONG_ATTEMPTS {
            let voided = attempt == MAX_WRONG_ATTEMPTS;
            assert!(
                matches!(devices.pair(&wrong, "Guess", t), Err(PairError::Wrong { voided: v }) if v == voided),
                "attempt {attempt}"
            );
        }
        assert!(matches!(
            devices.pair(&code, "Right, too late", t),
            Err(PairError::NoCode)
        ));
    }

    #[test]
    fn revoking_and_lapsing_drop_a_device_and_signal_its_connections() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (id, token) = devices.pair(&code, "Tablet", t).expect("paired");
        let watch = devices.watch(&id).expect("paired");
        assert!(devices.revoke(&id).expect("in memory"));
        assert!(*watch.borrow() || watch.has_changed().is_err());
        assert_eq!(devices.admit(token.as_bytes(), t.unix), None);
        assert!(!devices.revoke(&id).expect("in memory"), "already gone");
        assert!(devices.watch(&id).is_none());

        let code = devices.start_pairing(t).expect("random");
        let (id, token) = devices.pair(&code, "Laptop", t).expect("paired");
        let watch = devices.watch(&id).expect("paired");
        assert!(devices.contains(&id, t.unix + LAPSE - 1));
        assert_eq!(devices.admit(token.as_bytes(), t.unix + LAPSE), None);
        assert!(*watch.borrow() || watch.has_changed().is_err());
        assert!(devices.list(t.unix + LAPSE).is_empty());
    }

    #[test]
    fn use_postpones_the_lapse() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (id, token) = devices.pair(&code, "Tablet", t).expect("paired");
        let used = t.unix + LAPSE - 10;
        assert!(devices.admit(token.as_bytes(), used).is_some());
        assert!(devices.contains(&id, t.unix + LAPSE + 10));
        assert_eq!(devices.list(t.unix + LAPSE + 10)[0].last_used_at, used);
    }

    /// A cookie use re-sets the cookie only when it renews the lapse and the
    /// cookie is a day old, so at most once a day; a header use never does.
    #[test]
    fn the_cookie_is_renewed_at_most_once_a_day() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (_, token) = devices.pair(&code, "Browser", t).expect("paired");
        let renews = |at: u64| {
            devices
                .admit_cookie(token.as_bytes(), at)
                .map(|(_, _, update)| update == CookieUpdate::Renew)
        };
        assert_eq!(renews(t.unix), Some(false), "just set");
        assert_eq!(
            renews(t.unix + TOUCH_EVERY),
            Some(false),
            "renewed lapse, same day"
        );
        let day = t.unix + COOKIE_RENEW_EVERY;
        assert_eq!(renews(day), Some(true));
        assert_eq!(renews(day + 1), Some(false), "lapse not renewed");
        assert_eq!(renews(day + TOUCH_EVERY), Some(false), "once a day");
        // A header use renews the lapse but never re-sets a cookie.
        let next = day + COOKIE_RENEW_EVERY;
        assert!(devices.admit(token.as_bytes(), next).is_some());
        assert_eq!(renews(next + 1), Some(false), "lapse already renewed");
        assert_eq!(renews(next + TOUCH_EVERY), Some(true));
        assert_eq!(devices.admit_cookie(b"not-the-token", next), None);
    }

    /// A token expires 90 days after it was issued even when it is used every day, and
    /// its device is dropped and its connections closed then.
    #[test]
    fn a_token_used_every_day_still_expires() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (id, token) = devices.pair(&code, "Agent", t).expect("paired");
        let watch = devices.watch(&id).expect("paired");
        let mut day = t.unix;
        while day + 24 * 3600 < t.unix + TOKEN_LIFETIME {
            day += 24 * 3600;
            assert!(devices.admit(token.as_bytes(), day).is_some(), "day {day}");
        }
        assert!(devices.contains(&id, t.unix + TOKEN_LIFETIME - 1));
        assert_eq!(
            devices.admit(token.as_bytes(), t.unix + TOKEN_LIFETIME),
            None
        );
        assert!(*watch.borrow() || watch.has_changed().is_err());
        assert!(devices.list(t.unix + TOKEN_LIFETIME).is_empty());
    }

    /// Refreshing hands out a new token and starts a new lifetime; the old token admits
    /// until the new one is first presented and the grace after that has passed, and an
    /// open connection stays open.
    #[test]
    fn a_refreshed_token_replaces_the_old_one_after_a_grace() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (id, old) = devices.pair(&code, "Deck", t).expect("paired");
        let watch = devices.watch(&id).expect("paired");
        let at = t.unix + ROTATE_AFTER;
        let new = devices.refresh(&id, at).expect("refreshed");
        assert_ne!(new, old);
        assert!(!*watch.borrow() && watch.has_changed().is_ok_and(|changed| !changed));
        // The old token still admits: the device may not have the new one yet.
        assert_eq!(
            devices.admit(old.as_bytes(), at + 3600),
            Some((id.clone(), "Deck".to_owned()))
        );
        // The new one is presented: the old one works for the grace, then not.
        let used = at + 7200;
        assert!(devices.admit(new.as_bytes(), used).is_some());
        assert!(
            devices
                .admit(old.as_bytes(), used + PREVIOUS_GRACE - 1)
                .is_some()
        );
        assert_eq!(devices.admit(old.as_bytes(), used + PREVIOUS_GRACE), None);
        // The new token lives its own 90 days, used often enough not to lapse.
        for month in 1..=3 {
            assert!(
                devices
                    .admit(new.as_bytes(), at + month * 29 * 24 * 3600)
                    .is_some()
            );
        }
        assert!(devices.contains(&id, at + TOKEN_LIFETIME - 1));
        assert!(!devices.contains(&id, at + TOKEN_LIFETIME));
        assert!(matches!(
            devices.refresh(&id, at + TOKEN_LIFETIME),
            Err(RefreshError::Gone)
        ));
    }

    /// A device that refreshes again before it presented its new token never got it: it
    /// gets another, and the token it holds keeps working, but never past its own expiry.
    #[test]
    fn a_lost_refresh_leaves_the_held_token_working() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (id, held) = devices.pair(&code, "Deck", t).expect("paired");
        let first = devices.refresh(&id, t.unix + 10).expect("refreshed");
        let second = devices.refresh(&id, t.unix + 20).expect("refreshed again");
        assert_eq!(
            devices.admit(first.as_bytes(), t.unix + 30),
            None,
            "replaced"
        );
        assert!(devices.admit(held.as_bytes(), t.unix + 40).is_some());
        assert!(devices.admit(second.as_bytes(), t.unix + 50).is_some());
        assert!(
            devices
                .admit(held.as_bytes(), t.unix + 50 + PREVIOUS_GRACE)
                .is_none()
        );

        // Unclaimed, the traded token still dies at its own expiry.
        let (id, held) = {
            let code = devices.start_pairing(t).expect("random");
            devices.pair(&code, "Agent", t).expect("paired")
        };
        for month in 1..=3 {
            assert!(
                devices
                    .admit(held.as_bytes(), t.unix + month * 29 * 24 * 3600)
                    .is_some()
            );
        }
        let late = t.unix + TOKEN_LIFETIME - 10;
        devices.refresh(&id, late).expect("refreshed");
        assert!(devices.admit(held.as_bytes(), late + 5).is_some());
        assert_eq!(
            devices.admit(held.as_bytes(), t.unix + TOKEN_LIFETIME),
            None
        );
        assert!(
            devices.contains(&id, t.unix + TOKEN_LIFETIME),
            "the new one lives on"
        );
    }

    /// A browser's cookie gets a new token on the daily renewal once its token is a week
    /// old, and the old cookie keeps admitting until the new one comes back.
    #[test]
    fn a_week_old_cookie_is_rotated_on_its_renewal() {
        let devices = memory();
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (id, old) = devices.pair(&code, "Browser", t).expect("paired");
        let day6 = t.unix + ROTATE_AFTER - 24 * 3600;
        assert!(matches!(
            devices.admit_cookie(old.as_bytes(), day6),
            Some((_, _, CookieUpdate::Renew))
        ));
        let day7 = t.unix + ROTATE_AFTER;
        let Some((admitted, _, CookieUpdate::Rotated(new))) =
            devices.admit_cookie(old.as_bytes(), day7)
        else {
            panic!("expected a rotation");
        };
        assert_eq!(admitted, id);
        assert_eq!(new.len(), 64);
        assert!(matches!(
            devices.admit_cookie(old.as_bytes(), day7 + 1),
            Some((_, _, CookieUpdate::Keep))
        ));
        assert!(matches!(
            devices.admit_cookie(new.as_bytes(), day7 + 2),
            Some((_, _, CookieUpdate::Keep))
        ));
        assert_eq!(
            devices.admit_cookie(old.as_bytes(), day7 + 2 + PREVIOUS_GRACE),
            None
        );
        assert!(devices.contains(&id, day7 + LAPSE - 1));
    }

    #[test]
    fn the_file_keeps_digests_only_and_survives_a_restart() {
        let dir = scratch("file");
        let path = dir.join("token.devices");
        let devices = Devices::load(Some(path.clone())).expect("no file yet");
        let t = now();
        let code = devices.start_pairing(t).expect("random");
        let (id, token) = devices.pair(&code, "Tablet", t).expect("paired");
        let text = fs::read_to_string(&path).expect("written");
        assert!(!text.contains(&token), "{text}");
        assert!(
            text.contains(id.as_str()) && text.contains("Tablet"),
            "{text}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("exists").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "user-only");
        }

        let reloaded = Devices::load(Some(path.clone())).expect("reads");
        assert_eq!(
            reloaded.admit(token.as_bytes(), t.unix),
            Some((id.clone(), "Tablet".to_owned()))
        );
        assert!(reloaded.revoke(&id).expect("written"));
        let reloaded = Devices::load(Some(path.clone())).expect("reads");
        assert!(reloaded.list(t.unix).is_empty());

        fs::write(&path, "not json").expect("written");
        assert!(Devices::load(Some(path.clone())).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    /// A device file without token issue times dates them when it is read, and writes
    /// them back, so a restart never starts a token's lifetime again; a traded token is
    /// kept across a restart too.
    #[cfg(unix)]
    #[test]
    fn the_file_dates_undated_tokens_and_keeps_traded_ones() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("dated");
        let path = dir.join("token.devices");
        let token = "ab".repeat(32);
        let digest = blake3::hash(token.as_bytes()).to_hex();
        let old = format!(
            "{{\"version\":1,\"devices\":[{{\"device_id\":\"dev_1\",\"name\":\"Deck\",\
             \"digest\":\"{digest}\",\"paired_at\":100,\"last_used_at\":100}}]}}\n"
        );
        fs::write(&path, old).expect("written");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod");
        let read_at = 1_000;
        let devices = Devices::load_at(Some(path.clone()), read_at).expect("reads");
        let text = fs::read_to_string(&path).expect("rewritten");
        assert!(text.contains("\"issued_at\":1000"), "{text}");
        let id = jstream_protocol::DeviceId::new("dev_1");
        assert!(devices.contains(&id, read_at + 1));

        let new = devices.refresh(&id, read_at + 10).expect("refreshed");
        let reloaded = Devices::load_at(Some(path.clone()), read_at + 20).expect("reads");
        assert!(reloaded.admit(token.as_bytes(), read_at + 30).is_some());
        assert!(reloaded.admit(new.as_bytes(), read_at + 40).is_some());
        let text = fs::read_to_string(&path).expect("written");
        assert!(!text.contains(&new) && !text.contains(&token), "{text}");
        assert!(text.contains("\"until\""), "{text}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// #344: a device file whose DACL lets everyone read it is refused.
    #[cfg(windows)]
    #[test]
    fn a_device_file_other_users_can_read_is_refused_on_windows() {
        let dir = scratch("dacl");
        let path = dir.join("token.devices");
        let devices = Devices::load(Some(path.clone())).expect("no file yet");
        let code = devices.start_pairing(now()).expect("OS randomness");
        devices.pair(&code, "Tablet", now()).expect("paired");
        assert!(
            Devices::load(Some(path.clone())).is_ok(),
            "its own DACL passes"
        );

        // Everyone (S-1-1-0) may read it now.
        let granted = std::process::Command::new("icacls")
            .arg(&path)
            .args(["/grant", "*S-1-1-0:R"])
            .output()
            .expect("icacls runs");
        assert!(granted.status.success(), "{granted:?}");
        let error = Devices::load(Some(path.clone()))
            .err()
            .map(|e| e.to_string());
        assert!(
            error
                .as_deref()
                .is_some_and(|e| e.contains("accessible to other users")),
            "{error:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_device_file_other_users_can_read_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        let path = dir.join("token.devices");
        fs::write(&path, "{\"version\":1,\"devices\":[]}\n").expect("written");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod");
        let error = Devices::load(Some(path.clone()))
            .err()
            .map(|e| e.to_string());
        assert!(
            error.as_deref().is_some_and(|e| e.contains("mode 644")),
            "{error:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_are_short_visible_text() {
        assert_eq!(check_name("  Tablet "), Ok("Tablet"));
        assert!(check_name("   ").is_err());
        assert!(check_name(&"x".repeat(65)).is_err());
        assert!(check_name(&"é".repeat(64)).is_ok());
        assert!(check_name("bad\nname").is_err());
    }
}
