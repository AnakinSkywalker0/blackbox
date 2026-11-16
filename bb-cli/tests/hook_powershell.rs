//! The PowerShell hook, run in real Windows PowerShell 5.1. `Get-History` is replaced by a
//! function (Add-History refuses made-up entries), and `prompt` is called directly after
//! a failing native command, which is exactly what PowerShell does at the next prompt.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::Command;

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bb-hook-ps-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn powershell_available() -> bool {
    Command::new("powershell").args(["-NoProfile", "-Command", "exit 0"]).status().map(|s| s.success()).unwrap_or(false)
}

#[test]
fn quoted_commands_are_recorded_verbatim_and_lastexitcode_is_left_alone() {
    if !powershell_available() {
        eprintln!("skipped: no Windows PowerShell here");
        return;
    }
    let d = tmp("quotes");
    let bb = PathBuf::from(env!("CARGO_BIN_EXE_bb"));
    let profile = d.join("profile.ps1");
    let st = Command::new(&bb).args(["hook", "install", "powershell", "--profile"]).arg(&profile).output().unwrap();
    assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stderr));

    // The hook writes to the default database, so point LOCALAPPDATA at the temp folder.
    let la = d.join("la");
    let script = d.join("t.ps1");
    std::fs::write(
        &script,
        r#"param($bbdir, $la, $profile)
$env:PATH = "$bbdir;$env:PATH"; $env:LOCALAPPDATA = $la
. $profile
$global:fakeId = 0
function global:Get-History { param($Count) [pscustomobject]@{ Id = $global:fakeId; CommandLine = $global:fakeLine } }
foreach ($line in @('git commit -m "fix it" --amend', 'echo a" --db C:\elsewhere.db', "it's -x")) {
  $global:fakeId++; $global:fakeLine = $line
  cmd /c "exit 3"
  $null = prompt
  "LEC=$LASTEXITCODE"
}
"#,
    )
    .unwrap();
    let o = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg(bb.parent().unwrap())
        .arg(&la)
        .arg(&profile)
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(out.lines().filter(|l| l.trim() == "LEC=3").count(), 3, "$LASTEXITCODE must stay the failed command's: {out}");

    let db: &Path = &la.join("blackbox").join("bb.db");
    let store = Command::new(&bb).arg("--db").arg(db).args(["failures", "-n", "10"]).output().unwrap();
    let text = String::from_utf8_lossy(&store.stdout);
    for want in ["git commit -m \"fix it\" --amend", "echo a\" --db C:\\elsewhere.db", "it's -x"] {
        assert!(text.contains(want), "{want:?} must be recorded as typed:\n{text}");
    }
    let _ = std::fs::remove_dir_all(&d);
}
