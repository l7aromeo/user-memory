//! The folders a tool step works in, and the checkouts that hold them
//! (#326): a session's scope follows the repositories its steps work in,
//! not only its own folder. A command works in the folder each of its
//! segments runs in and in each folder its path words name; a file tool,
//! in its file's folder. Only the top folder of each checkout is found
//! here, by its parent folders alone, with no git spawned
//! ([`walk_to_checkout`]): a tool hook can't afford git's 19 ms a folder.
//! The project each checkout gives is resolved by git at the next prompt,
//! session start or subagent start, which joins it to the scope.

use super::recall::WorkedRoot;
use crate::{
    memory::{
        matcher::CommandWords,
        target::{Base, StepPath},
    },
    project::tags::{Walked, walk_to_checkout},
};
use std::path::{Component, Path, PathBuf};

/// The most folders one step counts, in the order it names them: each
/// costs a walk up its parents, about 0.1 ms, so a `cat` of a thousand
/// files stays within the tool hook's limit, while a step naming more
/// repositories than the session joins (`MAX_WORKED_IN`) still has them
/// all counted.
pub(super) const MAX_STEP_FOLDERS: usize = 64;

/// Where a tool step works: each path it touches, absolute, in the order of
/// the matcher's places, and the folders it works in, each once.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Worked {
    /// Each place, from its segment's folder; none for one only the shell
    /// can read (`$DIR/x`).
    pub(super) places: Vec<Option<PathBuf>>,
    pub(super) folders: Vec<PathBuf>,
}

/// The folder a subshell level runs in: `None` once a `cd` named one that
/// can't be read without running the shell (`cd "$DIR"`, `cd -`), and the
/// folders `pushd` saved for `popd`.
#[derive(Clone)]
struct Frame {
    folder: Option<PathBuf>,
    pushed: Vec<Option<PathBuf>>,
}

/// Where a command line works, from `start` (the payload's `cwd`, which in
/// Codex is the command's `workdir`): the folder each of its `segments`
/// runs in, after the `cd`, `pushd` and `popd` before it in its subshell
/// and its own `git -C`, a `cd`'s target, and each of its `places` (the
/// matcher's, by segment), resolved against its segment's folder. `~` is
/// `home`.
pub(super) fn command(
    start: &Path,
    home: Option<&Path>,
    segments: &[CommandWords],
    places: &[(usize, String)],
) -> Worked {
    let mut found = Found::default();
    let mut runs_in: Vec<Option<PathBuf>> = Vec::with_capacity(segments.len());
    let mut frames = vec![Frame {
        folder: Some(start.to_path_buf()),
        pushed: Vec::new(),
    }];
    for segment in segments {
        // A subshell starts where its parent is; leaving it drops what it
        // changed.
        frames.truncate(segment.depth + 1);
        while frames.len() <= segment.depth {
            let parent = frames.last().cloned().expect("frames start with one");
            frames.push(Frame {
                pushed: Vec::new(),
                ..parent
            });
        }
        let frame = &mut frames[segment.depth];
        let mut folder = frame.folder.clone();
        let mut words = segment.words.iter().map(String::as_str);
        let program = words.next().unwrap_or_default();
        let args: Vec<&str> = words.collect();
        match program {
            "cd" | "pushd" | "popd" => {
                found.add(folder.as_deref());
                // `-` is the folder before, which only the shell knows.
                let target = args
                    .iter()
                    .copied()
                    .find(|arg| *arg == "-" || !arg.starts_with('-'));
                let next = match (program, target) {
                    ("popd", _) => frame.pushed.pop().unwrap_or(None),
                    (_, None) => home.map(Path::to_path_buf),
                    (_, Some(target)) => resolve(folder.as_deref(), home, target),
                };
                if program == "pushd" {
                    frame.pushed.push(folder.clone());
                }
                found.add(next.as_deref());
                frame.folder = next;
                runs_in.push(folder);
                continue;
            }
            "git" => {
                let mut at = args.iter();
                while let Some(&arg) = at.next() {
                    if arg == "-C" {
                        folder = at
                            .next()
                            .and_then(|dir| resolve(folder.as_deref(), home, dir));
                    } else if !arg.starts_with('-') {
                        break;
                    }
                }
            }
            _ => {}
        }
        found.add(folder.as_deref());
        runs_in.push(folder);
    }
    let places: Vec<Option<PathBuf>> = places
        .iter()
        .map(|(segment, path)| {
            let folder = runs_in.get(*segment).cloned().flatten();
            resolve(folder.as_deref(), home, path)
        })
        .collect();
    for place in places.iter().flatten() {
        found.add(Some(place));
    }
    Worked {
        places,
        folders: found.folders,
    }
}

/// Where a file tool works: each of its `files`, resolved against `start`
/// when relative.
pub(super) fn files(start: &Path, home: Option<&Path>, files: &[&str]) -> Worked {
    let places: Vec<Option<PathBuf>> = files
        .iter()
        .map(|file| resolve(Some(start), home, file))
        .collect();
    let mut found = Found::default();
    for place in places.iter().flatten() {
        found.add(Some(place));
    }
    Worked {
        places,
        folders: found.folders,
    }
}

/// The top folder of the checkout `path` is in, canonical, and `path`'s
/// names from it; none outside every checkout. A path that doesn't exist
/// yet, as a file a command will write, is in the checkout of the nearest
/// folder above it that does. A folder git alone can settle (its
/// environment changes the search, or it is inside a git folder) is taken
/// as its own top folder, for git to resolve.
fn checkout(path: &Path) -> Option<(PathBuf, Vec<String>)> {
    let existing = path.ancestors().find(|dir| dir.exists())?;
    let rest = path.strip_prefix(existing).ok()?;
    let canonical = dunce::canonicalize(existing).ok()?.join(rest);
    let root = match walk_to_checkout(existing) {
        Walked::Root(root) => root,
        Walked::Unsure => dunce::canonicalize(existing).ok()?,
        Walked::Outside => return None,
    };
    let names = canonical
        .strip_prefix(&root)
        .ok()?
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    Some((root, names))
}

/// The top folder of each checkout `folders` are in ([`checkout`]), first
/// found first and each once.
pub(super) fn checkout_roots(folders: &[PathBuf]) -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    for folder in folders {
        let Some((root, _)) = checkout(folder) else {
            continue;
        };
        let root = root.to_string_lossy().into_owned();
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots
}

/// `path` as a memory's path target is matched against it: its names from
/// its checkout's top folder, in that checkout's project as `roots` (the
/// session's recall state) has it resolved. A checkout not resolved yet, or
/// with no project, takes only global path targets until the next prompt
/// resolves it; a path in no checkout takes none.
pub(super) fn step_path(path: Option<&Path>, roots: &[WorkedRoot]) -> StepPath {
    let Some((root, names)) = path.and_then(checkout) else {
        return StepPath {
            base: Base::Outside,
            names: Vec::new(),
        };
    };
    let root = root.to_string_lossy();
    let base = match roots.iter().find(|known| known.root == root) {
        Some(WorkedRoot {
            project: Some(project),
            ..
        }) if !project.is_empty() => Base::Project(project.clone()),
        _ => Base::Unresolved,
    };
    StepPath { base, names }
}

/// The top folder of the checkout `folder` is in, for the session's own
/// folder, whose project the hook resolving it knows already.
pub(super) fn own_root(folder: &Path) -> Option<String> {
    checkout(folder).map(|(root, _)| root.to_string_lossy().into_owned())
}

/// `path` as a folder from `folder`: `~` and `~/…` from `home`, a relative
/// one from `folder`, with `.` and `..` taken out by name, as a shell's
/// `cd` does. None for a word only the shell can read: one with a
/// variable, a command substitution or `-`, or a relative one from a
/// folder that is unknown.
fn resolve(folder: Option<&Path>, home: Option<&Path>, path: &str) -> Option<PathBuf> {
    if path.is_empty() || path == "-" || path.contains(['$', '`']) {
        return None;
    }
    let joined = if path == "~" {
        home?.to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/") {
        home?.join(rest)
    } else if path.starts_with('~') {
        // `~user` names another user's home, which only the shell reads.
        return None;
    } else if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        folder?.join(path)
    };
    let mut normal = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    Some(normal)
}

/// Folders found so far, each once, up to [`MAX_STEP_FOLDERS`].
#[derive(Default)]
struct Found {
    folders: Vec<PathBuf>,
}

impl Found {
    fn add(&mut self, folder: Option<&Path>) {
        if let Some(folder) = folder
            && !self.full()
            && !self.folders.iter().any(|known| known == folder)
        {
            self.folders.push(folder.to_path_buf());
        }
    }

    fn full(&self) -> bool {
        self.folders.len() >= MAX_STEP_FOLDERS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    /// Folders of segments given as (depth, words, path words).
    fn folders(start: &str, segments: &[(usize, &str, &[&str])]) -> Vec<String> {
        let words: Vec<CommandWords> = segments
            .iter()
            .map(|(depth, line, _)| CommandWords {
                depth: *depth,
                words: words(line),
            })
            .collect();
        let places: Vec<(usize, String)> = segments
            .iter()
            .enumerate()
            .flat_map(|(at, (_, _, paths))| paths.iter().map(move |path| (at, (*path).to_owned())))
            .collect();
        command(Path::new(start), Some(Path::new("/h")), &words, &places)
            .folders
            .into_iter()
            .map(|folder| folder.to_string_lossy().replace('\\', "/"))
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn git_c_works_in_its_folder_for_its_segment_only() {
        assert_eq!(
            folders(
                "/w",
                &[(0, "git -C api log --oneline -3", &[]), (0, "ls", &[])]
            ),
            ["/w/api", "/w"]
        );
        assert_eq!(
            folders("/w", &[(0, "git -C api -C ../web status", &[])]),
            ["/w/web"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn cd_moves_the_segments_after_it_until_its_subshell_ends() {
        // S2: `cd web && npm test`.
        assert_eq!(
            folders("/w", &[(0, "cd web", &[]), (0, "npm test", &[])]),
            ["/w", "/w/web"]
        );
        // S3: `(cd web; make) && cargo test`.
        assert_eq!(
            folders(
                "/w",
                &[(1, "cd web", &[]), (1, "make", &[]), (0, "cargo test", &[])]
            ),
            ["/w", "/w/web"]
        );
        // A `cd` with no folder, or `~`, goes home; `cd -` is unknown.
        assert_eq!(
            folders("/w", &[(0, "cd", &[]), (0, "ls", &[])]),
            ["/w", "/h"]
        );
        assert_eq!(
            folders("/w", &[(0, "cd -", &[]), (0, "ls x/y", &["x/y"])]),
            ["/w"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn pushd_and_popd_go_and_come_back() {
        assert_eq!(
            folders(
                "/w",
                &[
                    (0, "pushd api", &[]),
                    (0, "popd", &[]),
                    (0, "cat b/c.md", &["b/c.md"])
                ]
            ),
            ["/w", "/w/api", "/w/b/c.md"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn path_words_resolve_from_their_segments_folder() {
        // S5 and P6.
        assert_eq!(
            folders(
                "/w",
                &[(
                    0,
                    "cat api/README.md web/README.md",
                    &["api/README.md", "web/README.md"]
                )]
            ),
            ["/w", "/w/api/README.md", "/w/web/README.md"]
        );
        assert_eq!(
            folders(
                "/w/api",
                &[
                    (0, "cd docs", &[]),
                    (0, "sed -n 1,5p guide.md", &["guide.md"])
                ]
            ),
            ["/w/api", "/w/api/docs", "/w/api/docs/guide.md"]
        );
        // `~`, `..` and variables.
        assert_eq!(
            folders(
                "/w/api",
                &[(
                    0,
                    "cat ~/.zshrc ../web/x $D/y",
                    &["~/.zshrc", "../web/x", "$D/y"]
                )]
            ),
            ["/w/api", "/h/.zshrc", "/w/web/x"]
        );
    }

    #[test]
    fn a_step_counts_at_most_its_cap_of_folders() {
        let paths: Vec<String> = (0..MAX_STEP_FOLDERS * 2)
            .map(|n| format!("d{n}/f"))
            .collect();
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        assert_eq!(folders("/w", &[(0, "cat", &refs)]).len(), MAX_STEP_FOLDERS);
    }
}
