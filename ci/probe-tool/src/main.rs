// SPDX-License-Identifier: AGPL-3.0-or-later
// PROBE (T-3477, never lands). probe-tool untar|untgz <archive> <dir> | read <dir> | link <from> <to>
use std::io::{self, Read};
use std::path::Path;
use std::time::Instant;
use std::{env, fs};

fn read_tree(dir: &Path, buf: &mut [u8]) -> io::Result<u64> {
    let mut n = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            n += read_tree(&entry.path(), buf)?;
        } else {
            let mut f = fs::File::open(entry.path())?;
            while f.read(buf)? > 0 {}
            n += 1;
        }
    }
    Ok(n)
}

fn link_tree(from: &Path, to: &Path) -> io::Result<u64> {
    fs::create_dir_all(to)?;
    let mut n = 0;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            n += link_tree(&entry.path(), &target)?;
        } else {
            fs::hard_link(entry.path(), &target)?;
            n += 1;
        }
    }
    Ok(n)
}

fn main() -> io::Result<()> {
    let a: Vec<String> = env::args().collect();
    let started = Instant::now();
    let files = match a.get(1).map(String::as_str) {
        Some("untar") => {
            let f = io::BufReader::with_capacity(1 << 20, fs::File::open(&a[2])?);
            fs::create_dir_all(&a[3])?;
            tar::Archive::new(f).unpack(&a[3])?;
            0
        }
        Some("untgz") => {
            let f = io::BufReader::with_capacity(1 << 20, fs::File::open(&a[2])?);
            fs::create_dir_all(&a[3])?;
            tar::Archive::new(flate2::read::GzDecoder::new(f)).unpack(&a[3])?;
            0
        }
        Some("read") => read_tree(Path::new(&a[2]), &mut vec![0u8; 1 << 20])?,
        Some("link") => link_tree(Path::new(&a[2]), Path::new(&a[3]))?,
        _ => {
            eprintln!("usage: probe-tool untar|untgz <archive> <dir> | read <dir> | link <from> <to>");
            std::process::exit(2);
        }
    };
    println!("probe-tool {}: {} ms, {} files", a[1], started.elapsed().as_millis(), files);
    Ok(())
}
