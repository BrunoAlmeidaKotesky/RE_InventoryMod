//! Copies of the save, kept in case an item goes missing.
//!
//! # Why
//!
//! Every serious report against this mod has been the same kind: something
//! the player was carrying is gone, and by the time they notice, the only
//! save they have was written after it went. A fix helps the next player. It
//! does nothing for the one who already lost the item.
//!
//! So the mod keeps its own history. Each copy is the pair that belongs
//! together — the game's save file and the mod's side file, taken at the
//! same moment — in a folder of its own under `re0inv_backups` beside the
//! game. Going back is copying the two files back.
//!
//! # When
//!
//! - Once when the game starts, before anything has been written. Both files
//!   are at rest and agree with each other, by construction: they were left
//!   that way by the last session.
//! - After every save. The mod hears about a save before the game writes its
//!   file, so the copy waits: until the game's file has a modification time
//!   later than the request and has then been quiet for a moment.
//!
//! A copy identical to the newest one already kept is not made, so starting
//! the game ten times without saving does not push ten real backups out.
//!
//! # What it does not touch
//!
//! Nothing here writes to the game's save or to the side file. Pruning
//! removes only folders this module named, only the two files it put in
//! them, and then the folder if that left it empty — never anything
//! recursive, so a file the player dropped into one keeps the folder alive.
//!
//! All of it runs on the mod's own thread. No game memory is read.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use crate::core::logging::{log_debug, log_info, log_warn};

/// The game's save file, as Steam names it.
const SAVE_NAME: &str = "data0.bin";
/// The folder the copies go in, beside the game.
pub const FOLDER: &str = "re0inv_backups";
/// The game's Steam application id, which names its folder under `userdata`.
const STEAM_APP: &str = "339340";

/// How long the game's file must have gone unwritten before it is copied.
const QUIET: Duration = Duration::from_secs(2);
/// How long to wait for the game to write its file before copying anyway.
const PATIENCE: Duration = Duration::from_secs(30);
/// How often a pending copy is looked at. The caller polls far more often.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Slack when comparing a file's time with the clock, for coarse file times.
const CLOCK_SLACK: Duration = Duration::from_secs(1);

/// What a copy is being made for; it ends up in the folder's name.
pub enum Reason {
    /// The game has just started and nothing has been written yet.
    Start,
    /// The player saved to this slot.
    Save(u32),
}

struct Due {
    label: String,
    asked: Instant,
    asked_on_the_clock: SystemTime,
    /// Whether the game is about to write its file and must be waited for.
    after_a_write: bool,
}

struct State {
    root: PathBuf,
    side_file: PathBuf,
    keep: usize,
    /// The game's save file. `None` until found, and for good if the search
    /// gave up.
    save_file: Option<PathBuf>,
    gave_up_searching: bool,
    due: Option<Due>,
    next_look: Instant,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Turns backups on and asks for the first one.
///
/// Not calling this is how backups are switched off: every other function
/// here does nothing until it has run.
pub fn configure(game_dir: &Path, side_file: PathBuf, keep: usize) {
    let root = game_dir.join(FOLDER);

    if let Ok(mut state) = STATE.lock() {
        *state = Some(State {
            root: root.clone(),
            side_file,
            keep: keep.max(1),
            save_file: None,
            gave_up_searching: false,
            due: None,
            next_look: Instant::now(),
        });
    }

    log_info!("Backups: keeping the last {keep} in {}.", root.display());
    request(Reason::Start);
}

/// Asks for a copy. It is made by `tick`, later, on the mod's own thread.
///
/// A request replaces one still waiting. Two saves in quick succession end
/// in one copy, of the later state, which is the one worth having.
pub fn request(reason: Reason) {
    let Ok(mut state) = STATE.lock() else { return };
    let Some(state) = state.as_mut() else { return };

    let (label, after_a_write) = match reason {
        Reason::Start => ("start".to_string(), false),
        Reason::Save(slot) => (format!("save-slot-{}", slot + 1), true),
    };

    state.due = Some(Due {
        label,
        asked: Instant::now(),
        asked_on_the_clock: SystemTime::now(),
        after_a_write,
    });
}

/// Makes a pending copy once its files are ready. Cheap when nothing is due.
pub fn tick() {
    // Its caller is the mod's polling loop; a panic here would end it, and
    // with it scrolling and everything else that loop does.
    let _ = std::panic::catch_unwind(|| {
        let Ok(mut guard) = STATE.lock() else { return };
        let Some(state) = guard.as_mut() else { return };

        if state.due.is_none() {
            return;
        }

        let now = Instant::now();
        if now < state.next_look {
            return;
        }
        state.next_look = now + LOOK_EVERY;

        let waited = state.due.as_ref().map_or(Duration::ZERO, |due| now.duration_since(due.asked));

        if state.save_file.is_none() && !state.gave_up_searching {
            state.save_file = locate_save();

            match &state.save_file {
                Some(path) => log_info!("Backups: the game's save is {}.", path.display()),
                None if waited >= PATIENCE => {
                    state.gave_up_searching = true;
                    log_warn!(
                        "Backups: could not find the game's save file, so only the mod's own \
                         file is being copied. Items in the first six slots are not covered."
                    );
                }
                // Steam's client may not be loaded yet this early. Look again.
                None => return,
            }
        }

        let Some(due) = state.due.as_ref() else { return };

        if due.after_a_write && waited < PATIENCE {
            let ready = match &state.save_file {
                Some(save) => written_and_quiet(save, due.asked_on_the_clock),
                // No save file to watch: the side file was written before the
                // request, so a short pause is all there is to wait for.
                None => waited >= QUIET,
            };

            if !ready {
                return;
            }
        }

        let Some(due) = state.due.take() else { return };
        let files = [
            (SAVE_NAME.to_string(), state.save_file.clone()),
            (side_name(&state.side_file), Some(state.side_file.clone())),
        ];

        match snapshot(&state.root, &timestamp(), &due.label, &files) {
            Ok(Some(folder)) => log_info!("Backup written: {}.", folder.display()),
            Ok(None) => log_debug!("Backup skipped: nothing changed since the last one."),
            Err(e) => log_warn!("Backup failed: {e}."),
        }

        for folder in prune(&state.root, state.keep, &files) {
            log_debug!("Backup removed to make room: {folder}.");
        }
    });
}

/// The side file's own name, whatever folder it is in.
fn side_name(side_file: &Path) -> String {
    side_file
        .file_name()
        .map_or_else(|| "re0inv_saves.bin".to_string(), |name| name.to_string_lossy().into_owned())
}

/// Whether the game has written `save` since `asked` and then left it alone.
fn written_and_quiet(save: &Path, asked: SystemTime) -> bool {
    let Ok(written) = std::fs::metadata(save).and_then(|meta| meta.modified()) else {
        return false;
    };

    let since_request = written + CLOCK_SLACK >= asked;
    let quiet = written.elapsed().is_ok_and(|age| age >= QUIET);

    since_request && quiet
}

/// Copies the files that exist into a new folder under `root`.
///
/// Returns the folder, or `None` when there was nothing to copy or the
/// newest folder already holds exactly these bytes.
fn snapshot(
    root: &Path,
    stamp: &str,
    label: &str,
    files: &[(String, Option<PathBuf>)],
) -> io::Result<Option<PathBuf>> {
    // Read everything first: a folder is only made for something to put in it.
    let mut contents = Vec::new();
    for (name, source) in files {
        let Some(source) = source else { continue };
        match std::fs::read(source) {
            Ok(bytes) => contents.push((name.as_str(), bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }

    if contents.is_empty() {
        return Ok(None);
    }

    if let Some(newest) = folders(root).last() {
        let same = files.iter().all(|(name, _)| {
            let kept = std::fs::read(root.join(newest).join(name)).ok();
            let now = contents.iter().find(|(n, _)| n == name).map(|(_, bytes)| bytes);
            kept.as_ref() == now
        });

        if same {
            return Ok(None);
        }
    }

    std::fs::create_dir_all(root)?;

    // Two copies in the same second are possible in principle; neither may
    // land in the other's folder.
    let mut folder = root.join(format!("{stamp}_{label}"));
    let mut attempt = 2;
    while folder.exists() {
        folder = root.join(format!("{stamp}_{label}-{attempt}"));
        attempt += 1;
    }

    std::fs::create_dir(&folder)?;
    for (name, bytes) in &contents {
        std::fs::write(folder.join(name), bytes)?;
    }

    Ok(Some(folder))
}

/// Removes the oldest folders beyond `keep`, and says which.
fn prune(root: &Path, keep: usize, files: &[(String, Option<PathBuf>)]) -> Vec<String> {
    let all = folders(root);
    let excess = all.len().saturating_sub(keep);
    let mut removed = Vec::new();

    for name in all.into_iter().take(excess) {
        let folder = root.join(&name);

        for (file, _) in files {
            let _ = std::fs::remove_file(folder.join(file));
        }

        // Not recursive, on purpose: if anything else is in there, it is not
        // this module's to delete, and the folder stays.
        if std::fs::remove_dir(&folder).is_ok() {
            removed.push(name);
        }
    }

    removed
}

/// The backup folders under `root`, oldest first.
///
/// Only names this module could have written count. The stamp sorts as text
/// in the order of time, which is the whole reason for its shape.
fn folders(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };

    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| is_backup_name(name))
        .collect();

    names.sort();
    names
}

/// `YYYY-MM-DD_HH-MM-SS_` followed by a label.
fn is_backup_name(name: &str) -> bool {
    const SHAPE: &[u8] = b"dddd-dd-dd_dd-dd-dd_";
    let bytes = name.as_bytes();

    bytes.len() > SHAPE.len()
        && SHAPE.iter().zip(bytes).all(|(shape, byte)| match shape {
            b'd' => byte.is_ascii_digit(),
            other => byte == other,
        })
}

/// The local time, in the shape `is_backup_name` expects.
fn timestamp() -> String {
    let mut now = crate::win32::LocalTime::default();
    // Safety: the call fills the structure it is handed and keeps nothing.
    unsafe { crate::win32::GetLocalTime(&mut now) };

    format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    )
}

/// The game's save file, found through the Steam client loaded in this
/// process.
///
/// The game folder says nothing about where saves are: they live under the
/// Steam installation, which need not be on the same drive as the library
/// the game is in. The client's own module is always loaded from there.
fn locate_save() -> Option<PathBuf> {
    let steam = module_folder(b"steamclient.dll\0")?;
    find_save_under(&steam)
}

/// The folder a loaded module's file is in.
fn module_folder(name: &'static [u8]) -> Option<PathBuf> {
    // Safety: `name` is nul-terminated, and the buffer is as long as the
    // length passed with it.
    let path = unsafe {
        let module = crate::win32::GetModuleHandleA(name.as_ptr());
        if module.is_null() {
            return None;
        }

        let mut buffer = [0u8; 520];
        let length = crate::win32::GetModuleFileNameA(module, buffer.as_mut_ptr(), buffer.len() as u32);
        if length == 0 || length as usize >= buffer.len() {
            return None;
        }

        String::from_utf8_lossy(&buffer[..length as usize]).into_owned()
    };

    PathBuf::from(path).parent().map(Path::to_path_buf)
}

/// `<steam>\userdata\<account>\339340\remote\data0.bin`, for the account
/// whose save was written last when there is more than one.
fn find_save_under(steam: &Path) -> Option<PathBuf> {
    let accounts = std::fs::read_dir(steam.join("userdata")).ok()?;

    accounts
        .flatten()
        .map(|account| account.path().join(STEAM_APP).join("remote").join(SAVE_NAME))
        .filter_map(|save| {
            let written = std::fs::metadata(&save).and_then(|meta| meta.modified()).ok()?;
            Some((written, save))
        })
        .max_by_key(|(written, _)| *written)
        .map(|(_, save)| save)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A folder of its own for one test, under the system's temporary one.
    fn scratch(test: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("re0inv-backup-{}-{test}-{unique}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A save and a side file with the given contents, and the list `snapshot`
    /// takes.
    fn pair(folder: &Path, save: &[u8], side: &[u8]) -> Vec<(String, Option<PathBuf>)> {
        let save_path = folder.join("live-data0.bin");
        let side_path = folder.join("live-side.bin");
        std::fs::write(&save_path, save).unwrap();
        std::fs::write(&side_path, side).unwrap();

        vec![
            (SAVE_NAME.to_string(), Some(save_path)),
            ("re0inv_saves.bin".to_string(), Some(side_path)),
        ]
    }

    #[test]
    fn a_copy_holds_both_files_as_they_were() {
        let folder = scratch("pair");
        let root = folder.join(FOLDER);
        let files = pair(&folder, b"save one", b"side one");

        let made = snapshot(&root, "2026-11-28_21-03-15", "start", &files).unwrap().unwrap();

        assert_eq!(made.file_name().unwrap(), "2026-11-28_21-03-15_start");
        assert_eq!(std::fs::read(made.join(SAVE_NAME)).unwrap(), b"save one");
        assert_eq!(std::fs::read(made.join("re0inv_saves.bin")).unwrap(), b"side one");
    }

    #[test]
    fn nothing_changed_means_no_new_copy() {
        let folder = scratch("same");
        let root = folder.join(FOLDER);
        let files = pair(&folder, b"save", b"side");

        assert!(snapshot(&root, "2026-11-28_21-00-00", "start", &files).unwrap().is_some());
        assert!(snapshot(&root, "2026-11-28_21-05-00", "start", &files).unwrap().is_none());

        // One byte of either file is a change.
        let files = pair(&folder, b"save", b"side!");
        assert!(snapshot(&root, "2026-11-28_21-06-00", "save-slot-1", &files).unwrap().is_some());
        assert_eq!(folders(&root).len(), 2);
    }

    /// The first save of a new install: the mod's file does not exist yet.
    #[test]
    fn a_missing_file_is_left_out_not_an_error() {
        let folder = scratch("missing");
        let root = folder.join(FOLDER);
        let mut files = pair(&folder, b"save", b"side");
        files[1].1 = Some(folder.join("not-there.bin"));

        let made = snapshot(&root, "2026-11-28_21-00-00", "start", &files).unwrap().unwrap();
        assert!(made.join(SAVE_NAME).exists());
        assert!(!made.join("re0inv_saves.bin").exists());

        // And with the save not located at all, nothing to copy is not a copy.
        let none = [(SAVE_NAME.to_string(), None), ("re0inv_saves.bin".to_string(), Some(folder.join("not-there.bin")))];
        assert!(snapshot(&root, "2026-11-28_21-01-00", "start", &none).unwrap().is_none());
    }

    #[test]
    fn two_copies_in_one_second_do_not_share_a_folder() {
        let folder = scratch("second");
        let root = folder.join(FOLDER);

        let first = snapshot(&root, "2026-11-28_21-00-00", "save-slot-1", &pair(&folder, b"a", b"a")).unwrap().unwrap();
        let second = snapshot(&root, "2026-11-28_21-00-00", "save-slot-1", &pair(&folder, b"b", b"b")).unwrap().unwrap();

        assert_ne!(first, second);
        assert_eq!(std::fs::read(first.join(SAVE_NAME)).unwrap(), b"a");
        assert_eq!(std::fs::read(second.join(SAVE_NAME)).unwrap(), b"b");
    }

    #[test]
    fn the_oldest_go_first_and_only_beyond_the_limit() {
        let folder = scratch("prune");
        let root = folder.join(FOLDER);

        for minute in 0..5 {
            let files = pair(&folder, &[minute], &[minute]);
            snapshot(&root, &format!("2026-11-28_21-{minute:02}-00"), "save-slot-1", &files).unwrap().unwrap();
        }

        let files = pair(&folder, b"", b"");
        let removed = prune(&root, 3, &files);

        assert_eq!(
            removed,
            ["2026-11-28_21-00-00_save-slot-1", "2026-11-28_21-01-00_save-slot-1"]
        );
        assert_eq!(folders(&root).len(), 3);
        assert!(prune(&root, 3, &files).is_empty());
    }

    /// Nothing that is not this module's gets deleted: not a folder with
    /// another name, and not a file the player put in a backup folder.
    #[test]
    fn pruning_leaves_what_it_did_not_write() {
        let folder = scratch("foreign");
        let root = folder.join(FOLDER);

        for minute in 0..3 {
            let files = pair(&folder, &[minute], &[minute]);
            snapshot(&root, &format!("2026-11-28_21-{minute:02}-00"), "start", &files).unwrap().unwrap();
        }

        let mine = root.join("my own copies");
        std::fs::create_dir(&mine).unwrap();
        std::fs::write(mine.join("data0.bin"), b"keep me").unwrap();

        let oldest = root.join("2026-11-28_21-00-00_start");
        std::fs::write(oldest.join("note.txt"), b"before the boss").unwrap();

        let files = pair(&folder, b"", b"");
        let removed = prune(&root, 1, &files);

        assert_eq!(removed, ["2026-11-28_21-01-00_start"]);
        assert!(mine.join("data0.bin").exists());
        assert!(oldest.join("note.txt").exists());
        assert!(!oldest.join(SAVE_NAME).exists());
    }

    #[test]
    fn only_names_of_the_right_shape_count_as_backups() {
        assert!(is_backup_name("2026-11-28_21-03-15_start"));
        assert!(is_backup_name("2026-11-28_21-03-15_save-slot-12-2"));

        assert!(!is_backup_name("2026-11-28_21-03-15_"));
        assert!(!is_backup_name("2026-11-28 21-03-15_start"));
        assert!(!is_backup_name("backup-2026-11-28_21-03-15_start"));
        assert!(!is_backup_name("my own copies"));
    }

    #[test]
    fn the_save_written_last_is_the_one_found() {
        let steam = scratch("steam");
        let save_of = |account: &str| steam.join("userdata").join(account).join(STEAM_APP).join("remote");

        assert_eq!(find_save_under(&steam), None);

        std::fs::create_dir_all(save_of("111")).unwrap();
        std::fs::write(save_of("111").join(SAVE_NAME), b"older").unwrap();

        // An account that owns other games but not this one.
        std::fs::create_dir_all(steam.join("userdata").join("222").join("12345")).unwrap();

        assert_eq!(find_save_under(&steam), Some(save_of("111").join(SAVE_NAME)));

        std::fs::create_dir_all(save_of("333")).unwrap();
        let newer = save_of("333").join(SAVE_NAME);
        std::fs::write(&newer, b"newer").unwrap();
        let later = SystemTime::now() + Duration::from_secs(60);
        std::fs::File::options().write(true).open(&newer).unwrap().set_modified(later).unwrap();

        assert_eq!(find_save_under(&steam), Some(newer));
    }

    #[test]
    fn a_file_is_ready_once_written_after_the_request_and_left_alone() {
        let folder = scratch("ready");
        let save = folder.join(SAVE_NAME);
        std::fs::write(&save, b"x").unwrap();
        let set = |at: SystemTime| std::fs::File::options().write(true).open(&save).unwrap().set_modified(at).unwrap();

        let now = SystemTime::now();
        let asked = now - Duration::from_secs(10);

        // Written long before the request: the game has not saved yet.
        set(now - Duration::from_secs(60));
        assert!(!written_and_quiet(&save, asked));

        // Written after it, but a moment ago: possibly still being written.
        set(now);
        assert!(!written_and_quiet(&save, asked));

        // Written after it and quiet since.
        set(now - Duration::from_secs(5));
        assert!(written_and_quiet(&save, asked));

        assert!(!written_and_quiet(&folder.join("not-there.bin"), asked));
    }
}
