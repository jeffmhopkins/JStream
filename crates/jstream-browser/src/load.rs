//! What a page's last load says about it: the sentence a page that didn't load
//! reports, from the numbers the helper sends ([`ToEngine::Loaded`]'s CEF error code and
//! HTTP status), so the helper sends no text and no URL (ADR-0048).
//!
//! [`ToEngine::Loaded`]: crate::wire

/// What a page's main document load says about whether the page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadOutcome {
    /// It failed or the server refused it: why, said for a person.
    Failed(String),
    /// It loaded: an earlier failure no longer holds.
    Loaded,
    /// It says nothing either way (a load another replaced, or the end of the error page
    /// a failed load shows), so what was known stays.
    Unchanged,
}

/// CEF's `ERR_ABORTED`: a load another replaced, which is no failure of the page.
const ABORTED: i32 = -3;

/// The outcome of a main document load that ended with CEF error `error` (0 for none)
/// and HTTP `status` (0 for a page without one, such as a file, or the error page a
/// failed load shows).
///
/// A load with no status says nothing, so a page without HTTP (a local `file:` page)
/// that failed once keeps that failure until a load with a status succeeds. A source
/// pointed elsewhere opens a new page, which starts with none.
#[must_use]
pub fn load_outcome(error: i32, status: u32) -> LoadOutcome {
    match (error, status) {
        (ABORTED, _) => LoadOutcome::Unchanged,
        (0, 0) => LoadOutcome::Unchanged,
        (0, 400..) => LoadOutcome::Failed(http_failure(status)),
        (0, _) => LoadOutcome::Loaded,
        (error, _) => LoadOutcome::Failed(net_failure(error)),
    }
}

/// A server's refusal, by its status.
fn http_failure(status: u32) -> String {
    let what = match status {
        401 | 407 => "it asks for a sign-in, which a page in JStream can't give",
        403 => "the server refuses to show it (403 Forbidden)",
        404 | 410 => "the server has no page at that address (404 Not Found)",
        429 => "the server is turning away too many requests (429); it may load later",
        500..=599 => "the server failed to answer",
        _ => "the server refused the request",
    };
    format!("The page didn't load: {what} (HTTP {status}). Check the address.")
}

/// A load CEF couldn't complete, by its network error code.
fn net_failure(error: i32) -> String {
    let what = match error {
        -105 | -137 => {
            "the address's host name wasn't found. Check the address, and that this computer is online"
        }
        -106 => "this computer isn't connected to the internet",
        -102 => {
            "the server refused the connection. Check that it is running, and the address's port"
        }
        -7 | -118 => "the server didn't answer in time",
        -100 | -101 | -104 | -109 | -21 => {
            "the connection to the server failed. Check that this computer is online"
        }
        -6 => "its file isn't there",
        -10 => "its file can't be read: access is denied",
        -20 | -27 => "it was blocked",
        -299..=-200 => "the site's security certificate isn't valid, so it wasn't trusted",
        -300 => "the address isn't a valid URL",
        -301 => "a page can't load that kind of address",
        -310 => "it redirects too many times",
        -324 => "the server answered with nothing",
        _ => "the browser couldn't load it",
    };
    format!("The page didn't load: {what} (error {error}).")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_load_or_a_refusal_says_why_and_a_load_clears_it() {
        let failed = |error, status| match load_outcome(error, status) {
            LoadOutcome::Failed(why) => why,
            other => panic!("{error}/{status}: {other:?}"),
        };
        assert!(failed(-105, 0).contains("host name wasn't found"));
        assert!(failed(-105, 0).contains("(error -105)"));
        assert!(failed(-102, 0).contains("refused the connection"));
        assert!(failed(-202, 0).contains("certificate"));
        assert!(failed(-999, 0).contains("couldn't load it (error -999)"));
        assert!(failed(0, 404).contains("no page at that address (404 Not Found) (HTTP 404)"));
        assert!(failed(0, 503).contains("failed to answer (HTTP 503)"));
        assert_eq!(load_outcome(0, 200), LoadOutcome::Loaded);
        assert_eq!(load_outcome(0, 304), LoadOutcome::Loaded);
        // A load another replaced, and a load end with no status (a file page, or the
        // error page a failure shows), change nothing.
        assert_eq!(load_outcome(ABORTED, 0), LoadOutcome::Unchanged);
        assert_eq!(load_outcome(0, 0), LoadOutcome::Unchanged);
    }
}
