use std::fs::{self, File};
use std::io::{Read, Write};
use std::process::Command;

pub fn install_vb_cable_and_rename() -> Result<(), String> {
    let temp_dir = std::env::temp_dir().join("TwinAudio-VBCable");
    if temp_dir.exists() {
        let _ = fs::remove_dir_all(&temp_dir);
    }
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;

    let zip_path = temp_dir.join("VBCABLE_Driver_Pack45.zip");
    let resp = ureq::get("https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip")
        .set("User-Agent", "TwinAudio-Rust/2.0")
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;

    let mut reader = resp.into_reader();
    let mut out_file = File::create(&zip_path).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 65536];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out_file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    drop(out_file);

    let zip_file = File::open(&zip_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(zip_file).map_err(|e| e.to_string())?;
    archive.extract(&temp_dir).map_err(|e| e.to_string())?;

    let setup_exe = temp_dir.join("VBCABLE_Setup_x64.exe");
    if !setup_exe.exists() {
        return Err("VBCABLE_Setup_x64.exe not found in archive.".to_string());
    }

    let ps_cmd = format!(
        "Start-Process -FilePath '{}' -WorkingDirectory '{}' -Verb RunAs -Wait",
        setup_exe.display(),
        temp_dir.display()
    );

    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_cmd])
        .status()
        .map_err(|e| format!("Failed to launch VB-Cable setup: {e}"))?;

    if !status.success() {
        return Err("VB-Cable setup was cancelled or failed.".to_string());
    }

    Ok(())
}

pub fn rename_endpoint_to_twinaudio(device_id: &str) -> Result<(), String> {
    let idx = device_id
        .rfind('{')
        .ok_or_else(|| "Invalid endpoint ID".to_string())?;
    let guid = &device_id[idx..];
    let reg_path = format!(
        r"HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{}\Properties",
        guid
    );

    let inner = format!(
        "Set-ItemProperty -Path '{}' -Name '{{a45c254e-df1c-4efd-8020-67d146a850e0}},2' -Value 'TwinAudio'; Set-ItemProperty -Path '{}' -Name '{{b3f8fa53-0004-438e-9003-51a46e139bfc}},6' -Value 'TwinAudio'",
        reg_path, reg_path
    );
    let ps_cmd = format!(
        "Start-Process powershell.exe -ArgumentList '-NoProfile -ExecutionPolicy Bypass -Command \"{}\"' -Verb RunAs -Wait -WindowStyle Hidden",
        inner.replace('"', "`\"")
    );

    Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps_cmd])
        .status()
        .map_err(|e| format!("Failed to rename endpoint: {e}"))?;

    Ok(())
}
