//! Bản thử: khung chat chạy thành cửa sổ riêng. Xem `lib.rs`.

use std::path::{Path, PathBuf};

use branchpad_chat::{snapshot, ChatApp};
use branchpad_core::agent_history;
use cpui::Options;

/// Gốc repo của `path` (`git rev-parse --show-toplevel`); không phải repo thì giữ nguyên.
fn repo_root(path: &Path) -> PathBuf {
    std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .unwrap_or_else(|| path.to_path_buf())
}

fn main() -> Result<(), cpui::Error> {
    // branchpad-chat [repo] [--snapshot out.png] [--dark] [--prompt "chữ trong ô nhập"] [--send] [--model haiku]
    let mut args = std::env::args_os().skip(1);
    let mut size = (440.0f32, 760.0f32);
    let (mut path, mut snap, mut dark, mut prompt, mut send, mut model, mut open) = (None, None, false, None, false, None, None::<String>);
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("--snapshot") => snap = args.next().map(PathBuf::from),
            Some("--dark") => dark = true,
            Some("--size") => {
                if let Some((w, h)) = args.next().and_then(|v| v.to_str().and_then(|v| v.split_once('x')).and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))) {
                    size = (w, h);
                }
            }
            Some("--send") => send = true,
            Some("--open") => open = args.next().map(|m| m.to_string_lossy().into_owned()),
            Some("--model") => model = args.next().map(|m| m.to_string_lossy().into_owned()),
            Some("--prompt") => prompt = args.next().map(|p| p.to_string_lossy().into_owned()),
            _ => path = Some(PathBuf::from(a)),
        }
    }
    let arg = path.unwrap_or_else(|| PathBuf::from("."));
    let repo = repo_root(&arg.canonicalize().unwrap_or(arg));
    let name = repo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut app = ChatApp::new(repo);
    if let Some(p) = prompt {
        app.input = p;
    }
    if let Some(id) = open {
        // `--open <mã phiên>`: mở một phiên trong lịch sử (đo hiệu năng với chat dài).
        if let Some(Ok(r)) = app.history_dir.as_deref().map(|d| agent_history::load_session(d, &id)) {
            app.sessions = vec![branchpad_chat::session::Session::from_record(0, r)];
            app.active = 0;
        }
    }
    if send {
        // Phiên mới (không hỏi tiếp phiên cũ đã mở lại từ Branchpad).
        app.new_session();
        app.sessions[app.active].model = model;
        app.autosend = !app.input.trim().is_empty();
    }
    if let Some(out) = snap {
        return snapshot::render(&mut app, size.0, size.1, dark, &out, |a| a.autosend || a.detect.is_some() || a.sessions.iter().any(branchpad_chat::session::Session::is_running) || a.bench.as_ref().is_some_and(|b| b.2 < 30)).map_err(|e| {
            eprintln!("branchpad-chat: {e}");
            std::process::exit(1)
        });
    }
    let mut options = Options::new(format!("Chat AI — {name}")).size(size.0, size.1).min_size(340, 420);
    if dark || std::env::var_os("BRANCHPAD_BENCH").is_some() {
        options = options.appearance(cpui::Appearance::Dark);
    }
    cpui::run(options, app)
}
