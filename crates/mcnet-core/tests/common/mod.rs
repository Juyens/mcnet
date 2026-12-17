//! Helpers shared by the operation tests.

#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};

use mcnet_core::network::Network;
use mcnet_core::ops::init::{InitRequest, init};
use mcnet_core::report::{Code, Item, Level, Report};

/// A network in a temporary folder, created by `init`.
pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub network: Network,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("network");
        init(&InitRequest {
            folder: root.clone(),
            dry_run: false,
        })
        .unwrap();
        let network = Network::open(&root).unwrap();
        Self { dir, network }
    }

    pub fn root(&self) -> &Path {
        self.network.root()
    }

    /// A path outside the network, in the same temporary folder.
    pub fn outside(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    pub fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
        write(&self.root().join(rel), bytes);
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root().join(rel)).unwrap()
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.root().join(rel).exists()
    }
}

pub fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A jar holding the given files.
pub fn jar(files: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// A Bukkit plugin jar.
pub fn plugin_jar(name: &str, version: &str) -> Vec<u8> {
    jar(&[(
        "plugin.yml",
        &format!("name: {name}\nversion: {version}\nmain: a.B\n"),
    )])
}

/// The items of `report` with this level and code.
pub fn items(report: &Report, level: Level, code: Code) -> Vec<&Item> {
    report
        .items()
        .iter()
        .filter(|item| item.level == level && item.code == code)
        .collect()
}

/// `(code, path or message)` of every change, in order.
pub fn changes(report: &Report) -> Vec<(Code, String)> {
    report
        .items()
        .iter()
        .filter(|item| item.level == Level::Change)
        .map(|item| {
            (
                item.code,
                item.path
                    .clone()
                    .or(item.message.clone())
                    .unwrap_or_default(),
            )
        })
        .collect()
}
