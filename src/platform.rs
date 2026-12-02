//! Calls into the operating system that std does not offer, and the open
//! of a file another program may hold for a moment.

#[cfg(windows)]
pub mod windows;

use std::{fs::File, io, path::Path};

/// How long an open to read tries again while Windows refuses it
/// ([`windows::refused`]): a name another program deleted without POSIX
/// semantics (a FAT or network volume, or an older user-memory) until its
/// last reader closes, or a file a program opened without sharing, as a
/// scanner does for a moment with a file just written. Short, as a refusal
/// is, and well inside the tool hook's 100 ms.
#[cfg(windows)]
pub(crate) const REFUSED_READ_WAIT: std::time::Duration = std::time::Duration::from_millis(20);

/// The pause between two tries of a refused open.
#[cfg(windows)]
const REFUSED_READ_PAUSE: std::time::Duration = std::time::Duration::from_millis(2);

/// Opens `path` to read, on Windows tried again for up to
/// [`REFUSED_READ_WAIT`] while it refuses the open, so a file that is there
/// is not taken as missing. Every read of a file that another process
/// replaces while the hooks read it goes through it: the delivery files and
/// the connector's marker.
pub(crate) fn open_to_read(path: &Path) -> io::Result<File> {
    #[cfg(not(windows))]
    {
        File::open(path)
    }
    #[cfg(windows)]
    {
        let deadline = std::time::Instant::now() + REFUSED_READ_WAIT;
        loop {
            match File::open(path) {
                Err(err) if windows::refused(&err) && std::time::Instant::now() < deadline => {
                    #[cfg(test)]
                    testing::refused();
                    std::thread::sleep(REFUSED_READ_PAUSE);
                }
                opened => return opened,
            }
        }
    }
}

/// The bytes of the file at `path`, opened through [`open_to_read`].
pub(crate) fn read(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut open_to_read(path)?, &mut bytes)?;
    Ok(bytes)
}

/// A test's hook into a refused open.
#[cfg(all(test, windows))]
pub(crate) mod testing {
    use std::cell::RefCell;

    thread_local! {
        /// What [`when_refused`] runs at a refused open on this thread.
        static REFUSED: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    }

    /// Runs `body`, calling `refused` each time an open in it is refused
    /// and [`super::open_to_read`] is about to try again: a test ends a
    /// refusal there, at the read's own moment, where a sleep from another
    /// thread can be outlasted by a stalled runner.
    pub(crate) fn when_refused<T>(refused: impl FnMut() + 'static, body: impl FnOnce() -> T) -> T {
        REFUSED.set(Some(Box::new(refused)));
        let result = body();
        REFUSED.set(None);
        result
    }

    pub(super) fn refused() {
        REFUSED.with_borrow_mut(|refused| {
            if let Some(refused) = refused {
                refused();
            }
        });
    }
}
