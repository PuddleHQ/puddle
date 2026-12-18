// SPDX-License-Identifier: AGPL-3.0-or-later
use std::collections::HashSet;
use std::sync::Mutex;

use url::Url;

use super::*;

fn taken(names: &[&str]) -> impl Fn(&Path) -> bool {
    let set: HashSet<PathBuf> = names.iter().map(PathBuf::from).collect();
    move |p| set.contains(p)
}

#[test]
fn a_free_name_is_kept() {
    assert_eq!(
        free_path(Path::new("/d/notes.txt"), taken(&[])),
        PathBuf::from("/d/notes.txt")
    );
}

#[test]
fn a_taken_name_gets_a_number_before_the_extension() {
    assert_eq!(
        free_path(Path::new("/d/notes.txt"), taken(&["/d/notes.txt"])),
        PathBuf::from("/d/notes (1).txt")
    );
}

#[test]
fn the_number_counts_up_past_numbers_already_taken() {
    let exists = taken(&["/d/a.zip", "/d/a (1).zip", "/d/a (2).zip"]);
    assert_eq!(
        free_path(Path::new("/d/a.zip"), exists),
        PathBuf::from("/d/a (3).zip")
    );
}

#[test]
fn a_tar_archive_keeps_its_double_extension() {
    assert_eq!(
        free_path(Path::new("/d/src.tar.gz"), taken(&["/d/src.tar.gz"])),
        PathBuf::from("/d/src (1).tar.gz")
    );
}

#[test]
fn a_name_without_an_extension_gets_the_number_at_the_end() {
    assert_eq!(
        free_path(Path::new("/d/Makefile"), taken(&["/d/Makefile"])),
        PathBuf::from("/d/Makefile (1)")
    );
    assert_eq!(
        free_path(Path::new("/d/.bashrc"), taken(&["/d/.bashrc"])),
        PathBuf::from("/d/.bashrc (1)")
    );
}

#[test]
fn two_downloads_started_together_with_one_name_get_two_names() {
    let pending = Pending::default();
    let first = pending.reserve(Path::new("/d/a.txt"), |_| false);
    let second = pending.reserve(Path::new("/d/a.txt"), |_| false);
    assert_eq!(first, PathBuf::from("/d/a.txt"));
    assert_eq!(second, PathBuf::from("/d/a (1).txt"));
    pending.release(&first);
    assert_eq!(
        pending.reserve(Path::new("/d/a.txt"), |_| false),
        PathBuf::from("/d/a.txt")
    );
}

#[test]
fn the_notices_name_the_file_and_the_path() {
    let path = Path::new("Downloads").join("report (1).pdf");
    let path = path.as_path();
    let start = started(path);
    assert_eq!(start.title, "Downloading report (1).pdf");
    assert_eq!(start.body, "");
    assert_eq!(start.reveal, None);
    let done = saved(path);
    assert_eq!(done.title, "Downloaded report (1).pdf");
    assert_eq!(
        done.body,
        format!("Saved to {}. Click to show it.", path.display())
    );
    assert_eq!(done.reveal.as_deref(), Some(path));
    let bad = failed(path, failure_reason(true));
    assert_eq!(bad.title, "Could not download report (1).pdf");
    assert_eq!(
        bad.body,
        "The transfer stopped before the file was complete. Try the download again."
    );
    assert_eq!(bad.reveal, None);
    assert!(failure_reason(false).contains("does not exist"));
}

#[test]
fn a_long_or_odd_name_is_cut_and_cleaned_in_a_notice() {
    let long = format!("/d/{}.txt", "x".repeat(200));
    let title = started(Path::new(&long)).title;
    assert!(title.ends_with("..."));
    assert!(title.chars().count() < 100);
    assert_eq!(
        started(Path::new("/d/a\u{7}b.txt")).title,
        "Downloading ab.txt"
    );
    assert_eq!(
        started(Path::new("/")).title,
        "Downloading /",
        "a path with no file name is quoted whole"
    );
}

fn tracker() -> (Downloads, std::sync::Arc<Mutex<Vec<DownloadNote>>>) {
    let notes = std::sync::Arc::new(Mutex::new(Vec::new()));
    let sink = notes.clone();
    let downloads = Downloads::new(std::sync::Arc::new(move |n| sink.lock().unwrap().push(n)));
    (downloads, notes)
}

fn url(name: &str) -> Url {
    Url::parse(&format!("blob:http://demo.localhost:4800/{name}")).unwrap()
}

#[test]
fn a_download_into_a_taken_name_is_redirected_and_announced_and_reported() {
    let (downloads, notes) = tracker();
    let mut destination = PathBuf::from("/d/a.txt");
    downloads.requested(url("1"), &mut destination, taken(&["/d/a.txt"]));
    assert_eq!(destination, PathBuf::from("/d/a (1).txt"));
    downloads.finished(&url("1"), Some(destination.clone()), true, |_| true);
    let notes = notes.lock().unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].title, "Downloading a (1).txt");
    assert_eq!(notes[1].reveal.as_deref(), Some(Path::new("/d/a (1).txt")));
}

#[test]
fn a_failed_download_says_why_and_frees_its_name() {
    let (downloads, notes) = tracker();
    let mut first = PathBuf::from("/d/a.txt");
    downloads.requested(url("1"), &mut first, |_| false);
    downloads.finished(&url("1"), None, false, |_| false);
    assert_eq!(
        notes.lock().unwrap()[1].body,
        failure_reason(false),
        "a missing folder is named"
    );
    let mut again = PathBuf::from("/d/a.txt");
    downloads.requested(url("2"), &mut again, |_| false);
    assert_eq!(again, PathBuf::from("/d/a.txt"));
}

#[test]
fn an_end_with_no_start_and_no_path_says_nothing() {
    let (downloads, notes) = tracker();
    downloads.finished(&url("9"), None, true, |_| true);
    assert!(notes.lock().unwrap().is_empty());
}
