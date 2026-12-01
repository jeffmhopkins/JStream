//! Closing the main window while the open project has unsaved changes (ADR-0298): the
//! window stays open and the page asks the person Save, Don't save or Cancel
//! (`jstream-ui`'s `project::UnsavedDialog`), then answers through the `answer_close`
//! command.
//!
//! - **Asked once.** A close with unsaved changes is held and the page is asked
//!   (`bootstrap::close_script`). A second close while the page hasn't answered closes:
//!   a page that can't answer never traps the person, and the engine keeps the changes
//!   for the next start, which restores them.
//! - **Answers.** `close` closes (the page saved, or there was nothing to save),
//!   `discard` drops the kept changes first so the next start doesn't restore them
//!   (`Engine::discard_unsaved`), and `cancel` keeps the window open and asks again at
//!   the next close.
//! - **Not asked.** With no unsaved changes, or no engine, the window closes at once.
//!   Quitting the app another way (macOS's Quit, the system shutting down) isn't held:
//!   the engine keeps the changes and the next start restores them.
//!
//! Docs: apps/jstream-desktop/README.md#design

use jstream_core::Engine;
use std::sync::Weak;
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the main window may close, and whether the page is being asked.
#[derive(Debug, Default)]
pub struct Guard {
    engine: Weak<Engine>,
    asked: AtomicBool,
    allowed: AtomicBool,
}

impl Guard {
    /// The guard for the app's engine.
    pub fn new(engine: Weak<Engine>) -> Self {
        Guard {
            engine,
            asked: AtomicBool::new(false),
            allowed: AtomicBool::new(false),
        }
    }

    /// On a request to close the main window: whether to hold it open and ask the page.
    pub fn hold(&self) -> bool {
        if self.allowed.load(Ordering::SeqCst) {
            return false;
        }
        let unsaved = self
            .engine
            .upgrade()
            .is_some_and(|engine| engine.collection_unsaved());
        // A second close while the page is asked goes ahead.
        unsaved && !self.asked.swap(true, Ordering::SeqCst)
    }

    /// The page's answer: whether the window closes now. An answer it doesn't know
    /// changes nothing.
    pub fn answer(&self, answer: &str) -> bool {
        match answer {
            "cancel" => {
                self.asked.store(false, Ordering::SeqCst);
                false
            }
            "discard" => {
                if let Some(engine) = self.engine.upgrade() {
                    engine.discard_unsaved();
                }
                self.allowed.store(true, Ordering::SeqCst);
                true
            }
            "close" => {
                self.allowed.store(true, Ordering::SeqCst);
                true
            }
            other => {
                tracing::warn!(
                    answer = other,
                    "the page answered a close with an unknown word"
                );
                false
            }
        }
    }
}

/// The page's answer to a held close: closes the window it came from when the answer
/// says so.
#[cfg(webview)]
#[tauri::command]
pub(crate) fn answer_close(
    window: tauri::WebviewWindow,
    guard: tauri::State<'_, Guard>,
    answer: String,
) {
    if guard.answer(&answer)
        && let Err(error) = window.close()
    {
        tracing::warn!(%error, "the window did not close after the page's answer");
    }
}

#[cfg(test)]
mod tests {
    use super::Guard;
    use jstream_control::Control as _;
    use jstream_core::Engine;
    use jstream_protocol::{Batch, Call, Edit, Hello, PROTOCOL_VERSION, SceneId};
    use std::sync::Arc;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "jstream-desktop-closing-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(future)
    }

    /// One edit, which leaves the project unsaved.
    fn edit(engine: &Arc<Engine>) {
        let control = engine.connect();
        block_on(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("handshake");
        block_on(control.call(Call::Batch(Batch::single(Edit::SceneCreate {
            scene_id: SceneId::new("a"),
            name: "A".into(),
            role: None,
        }))))
        .expect("applied");
    }

    #[test]
    fn a_close_with_unsaved_changes_is_held_once() {
        let dir = scratch("held");
        let engine = Arc::new(
            Engine::new()
                .with_recovery_folder(dir.join("recovery"))
                .with_collection_file(dir.join("a.json"))
                .expect("a project"),
        );
        let guard = Guard::new(Arc::downgrade(&engine));
        assert!(!guard.hold(), "nothing to save");
        edit(&engine);
        assert!(guard.hold());
        assert!(!guard.hold(), "a second close goes ahead");
        assert!(!guard.answer("cancel"));
        assert!(guard.hold(), "asked again after a cancel");
        assert!(!guard.answer("what"));
        assert!(guard.answer("discard"));
        assert!(!guard.hold(), "allowed once answered");
        assert_eq!(
            std::fs::read_dir(dir.join("recovery"))
                .expect("the folder")
                .count(),
            0,
            "the dropped changes aren't kept for the next start"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_engine_never_holds() {
        assert!(!Guard::default().hold());
        assert!(Guard::default().answer("close"));
    }
}
