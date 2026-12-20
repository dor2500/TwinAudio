use std::fs::File;
use std::io::{Read, Write};
use std::process::Command;

use serde_json::Value;

use crate::models::ReleaseInfo;

pub const CURRENT_VERSION: (u32, u32, u32) = (3, 1, 1);
pub const CURRENT_VERSION_STR: &str = "v3.1.1";
pub const REPO_OWNER: &str = "dor2500";
pub const REPO_NAME: &str = "TwinAudio";

pub fn check_for_updates() -> Result<Option<ReleaseInfo>, String> {
    let url = format!(
        "https://api.github.com/repos/{}/{}/releases/latest",
        REPO_OWNER, REPO_NAME
    );

    let resp = ureq::get(&url)
        .set("User-Agent", "TwinAudio-Rust/2.0")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Network error: {e}"))?;

    let json: Value = resp
        .into_json()
        .map_err(|e| format!("Invalid JSON from GitHub: {e}"))?;

    let tag_name = json["tag_name"]
        .as_str()
        .unwrap_or("v0.0.0")
        .to_string();
    let parsed = parse_semver(&tag_name)
        .ok_or_else(|| format!("Invalid release tag: {tag_name}"))?;

    if parsed <= CURRENT_VERSION {
        return Ok(None);
    }

    let html_url = json["html_url"]
        .as_str()
        .unwrap_or("https://github.com/dor2500/TwinAudio/releases")
        .to_string();

    let mut installer_url = None;
    let mut installer_name = None;

    if let Some(assets) = json["assets"].as_array() {
        for asset in assets {
            if let Some(name) = asset["name"].as_str() {
                if name.to_ascii_lowercase().ends_with(".exe") {
                    installer_name = Some(name.to_string());
                    installer_url = asset["browser_download_url"].as_str().map(str::to_string);
                    break;
                }
            }
        }
    }

    Ok(Some(ReleaseInfo {
        tag_name,
        version: parsed,
        html_url,
        installer_download_url: installer_url,
        installer_file_name: installer_name,
    }))
}

pub fn download_and_run_installer(release: &ReleaseInfo) -> Result<(), String> {
    let Some(url) = &release.installer_download_url else {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", &release.html_url])
            .spawn();
        return Ok(());
    };

    let dest_path = std::env::temp_dir().join(format!("TwinAudio-Setup-{}.exe", release.tag_name));

    let resp = ureq::get(url)
        .set("User-Agent", "TwinAudio-Rust/3.1")
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;

    {
        let mut reader = resp.into_reader();
        let mut file = File::create(&dest_path).map_err(|e| format!("File create failed: {e}"))?;
        let mut buf = [0u8; 65536];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Read error: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .map_err(|e| format!("Write error: {e}"))?;
        }
        file.flush().map_err(|e| format!("Flush error: {e}"))?;
    }

    // Brief retry loop in case Windows Defender scans the newly downloaded executable
    let mut last_err = None;
    for _ in 0..6 {
        match Command::new(&dest_path)
            .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
            .spawn()
        {
            Ok(_) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    }

    Err(format!(
        "Failed to launch installer: {}",
        last_err.map(|e| e.to_string()).unwrap_or_default()
    ))
}

fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let clean = tag.trim_start_matches(['v', 'V']);
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}
