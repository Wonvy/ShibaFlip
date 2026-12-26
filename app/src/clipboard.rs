//! 双向剪贴板共享：支持文本、图片（截图）以及文件/文件夹的跨电脑复制粘贴。
//!
//! - 文本（<= 4 MB）和图片（<= 24 MB）直接同步写入系统剪贴板；
//! - 文件/文件夹（<= 256 MB，最多 2000 项）通过低优先级分片流传输到临时目录后写入系统 CF_HDROP，
//!   在对方资源管理器、桌面或任意应用里按 Ctrl+V 即可直接粘贴。
use crate::lang::tf;
use crate::link::Outlet;
use crate::log;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 24 * 1024 * 1024;
const MAX_FILES_BYTES: u64 = 256 * 1024 * 1024;
const MAX_FILES_COUNT: usize = 2000;
const CHUNK_SIZE: usize = 32 * 1024;
const KEEP_STAGED_DIRS: usize = 5;

const SUB_TEXT: u8 = b'T';
const SUB_DIB: u8 = b'I';
const SUB_FILES_BEGIN: u8 = b'B';
const SUB_FILES_END: u8 = b'E';
const SUB_FILES_CANCEL: u8 = b'X';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDir {
    Sending,
    Receiving,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferProgress {
    pub dir: TransferDir,
    pub files: usize,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub enum ClipItem {
    Text(String),
    Dib(Vec<u8>),
    Files(Vec<PathBuf>),
}

#[derive(Debug, Clone)]
struct FileEntry {
    rel: String,
    src: PathBuf,
    dir: bool,
    size: u64,
}

fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for p in parts {
        hasher.update(p);
    }
    hasher.finalize().into()
}

fn item_hash(item: &ClipItem) -> [u8; 32] {
    match item {
        ClipItem::Text(s) => sha256(&[b"T", s.as_bytes()]),
        ClipItem::Dib(b) => sha256(&[b"I", b]),
        ClipItem::Files(paths) => {
            let mut hasher = Sha256::new();
            hasher.update(b"F");
            for p in paths {
                hasher.update(p.to_string_lossy().as_bytes());
                hasher.update(b"\0");
                if let Ok(m) = fs::metadata(p) {
                    hasher.update(m.len().to_le_bytes());
                }
            }
            hasher.finalize().into()
        }
    }
}

/// 严格校验相对路径，杜绝路径穿越（`..`、盘符、绝对路径或空字符）。
pub fn sanitize_rel_path(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') || rel.starts_with('/') || rel.starts_with('\\') {
        return None;
    }
    let normalized = rel.replace('\\', "/");
    let mut clean = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        clean.push(part);
    }
    // 再用 std::path::Path 组件做一次双保险
    if clean.components().any(|c| !matches!(c, Component::Normal(_))) || clean.as_os_str().is_empty() {
        return None;
    }
    Some(clean)
}

fn collect_files(paths: &[PathBuf]) -> Result<(Vec<String>, Vec<FileEntry>, u64), String> {
    let mut roots = Vec::new();
    let mut entries = Vec::new();
    let mut total: u64 = 0;

    fn walk(
        src: &Path,
        rel_prefix: &str,
        entries: &mut Vec<FileEntry>,
        total: &mut u64,
    ) -> Result<(), String> {
        let meta = fs::symlink_metadata(src).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Ok(());
        }
        if entries.len() >= MAX_FILES_COUNT {
            return Err(format!("too many files (> {MAX_FILES_COUNT})"));
        }
        if meta.is_dir() {
            entries.push(FileEntry { rel: rel_prefix.to_string(), src: src.to_path_buf(), dir: true, size: 0 });
            let mut children: Vec<PathBuf> = fs::read_dir(src)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .collect();
            children.sort();
            for child in children {
                if let Some(name) = child.file_name().and_then(|n| n.to_str()) {
                    let sub = format!("{rel_prefix}/{name}");
                    walk(&child, &sub, entries, total)?;
                }
            }
        } else if meta.is_file() {
            let size = meta.len();
            *total = total.saturating_add(size);
            if *total > MAX_FILES_BYTES {
                return Err(format!("total size exceeds {} MB", MAX_FILES_BYTES / (1024 * 1024)));
            }
            entries.push(FileEntry { rel: rel_prefix.to_string(), src: src.to_path_buf(), dir: false, size });
        }
        Ok(())
    }

    for p in paths {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        if sanitize_rel_path(name).is_none() {
            continue;
        }
        roots.push(name.to_string());
        walk(p, name, &mut entries, &mut total)?;
    }
    Ok((roots, entries, total))
}

fn staging_root() -> PathBuf {
    std::env::temp_dir().join("ShibaFlip").join("clipboard")
}

fn prune_old_staging(root: &Path) {
    let Ok(rd) = fs::read_dir(root) else { return };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_dir().then(|| (m.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH), e.path()))
        })
        .collect();
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old) in dirs.into_iter().skip(KEEP_STAGED_DIRS) {
        let _ = fs::remove_dir_all(old);
    }
}

struct IncomingFile {
    path: PathBuf,
    expected: u64,
    written: u64,
    file: Option<File>,
}

struct IncomingTransfer {
    id: u64,
    dir: PathBuf,
    roots: Vec<PathBuf>,
    files: Vec<Option<IncomingFile>>,
    file_count: usize,
    done_bytes: u64,
    total_bytes: u64,
    last_report: Instant,
    /// 若来自跨屏拖拽落点，传输完成后在对应画面位置点击并 Ctrl+V 自动粘贴。
    drop_at: Option<[f64; 2]>,
}

struct State {
    last_remote_hash: Option<[u8; 32]>,
    last_written_seq: Option<u32>,
    incoming: Option<IncomingTransfer>,
}

type Notice = Arc<dyn Fn(String) + Send + std::marker::Sync>;
type ProgressCb = Arc<dyn Fn(TransferProgress) + Send + std::marker::Sync>;
type DropAction = Arc<dyn Fn([f64; 2]) + Send + std::marker::Sync>;

/// 挂在一条远程加密连接上的双向剪贴板同步器（Host 和 Viewer 共用同一套逻辑）。
pub struct Sync {
    outlet: Outlet,
    state: Arc<Mutex<State>>,
    upload_gen: Arc<AtomicU64>,
    stopping: Arc<AtomicBool>,
    notice: Notice,
    progress: ProgressCb,
    on_drop: Option<DropAction>,
    watcher: Option<JoinHandle<()>>,
}

impl Sync {
    pub fn start(
        outlet: Outlet,
        push_initial: bool,
        notice: Notice,
        progress: ProgressCb,
        on_drop: Option<DropAction>,
    ) -> Self {
        let state = Arc::new(Mutex::new(State { last_remote_hash: None, last_written_seq: None, incoming: None }));
        let upload_gen = Arc::new(AtomicU64::new(1));
        let stopping = Arc::new(AtomicBool::new(false));
        let (w_out, w_state, w_gen, w_stop, w_notice, w_prog) =
            (outlet.clone(), state.clone(), upload_gen.clone(), stopping.clone(), notice.clone(), progress.clone());
        let watcher = thread::spawn(move || watch_loop(w_out, w_state, w_gen, w_stop, push_initial, w_notice, w_prog));
        Self { outlet, state, upload_gen, stopping, notice, progress, on_drop, watcher: Some(watcher) }
    }

    /// 主动发送拖拽过来的文件列表；若带 drop_at，对方收完后会在目标位置自动执行粘贴。
    pub fn send_files(&self, paths: Vec<PathBuf>, drop_at: Option<[f64; 2]>) {
        if paths.is_empty() {
            return;
        }
        send_files_async(&self.outlet, paths, drop_at, &self.upload_gen, &self.stopping, &self.notice, &self.progress);
    }

    /// 取消当前正在进行的文件上传或接收，并通知对端清理临时目录。
    pub fn cancel_transfer(&self) {
        let cancelled_id = self.upload_gen.fetch_add(1, Ordering::SeqCst);
        let mut cancel_pkt = Vec::with_capacity(9);
        cancel_pkt.push(SUB_FILES_CANCEL);
        cancel_pkt.extend_from_slice(&cancelled_id.to_be_bytes());
        self.outlet.send(b'C', &cancel_pkt);
        if let Some(inc) = self.state.lock().unwrap().incoming.take() {
            let _ = fs::remove_dir_all(&inc.dir);
        }
        (self.progress)(TransferProgress {
            dir: TransferDir::Sending,
            files: 0,
            done_bytes: 0,
            total_bytes: 0,
            active: false,
        });
        log::info("clip", "file transfer cancelled by user");
    }

    /// 处理收到的 b'C'（剪贴板控制/文本/图片）和 b'D'（文件数据分片）消息。
    pub fn handle(&self, kind: u8, payload: &[u8]) {
        match kind {
            b'C' => self.handle_control(payload),
            b'D' => self.handle_chunk(payload),
            _ => {}
        }
    }

    fn handle_control(&self, payload: &[u8]) {
        let Some((&sub, body)) = payload.split_first() else { return };
        match sub {
            SUB_TEXT if body.len() <= MAX_TEXT_BYTES => {
                if let Ok(text) = std::str::from_utf8(body) {
                    let hash = sha256(&[b"T", text.as_bytes()]);
                    if let Ok(seq) = platform::write_text(text) {
                        let mut st = self.state.lock().unwrap();
                        st.last_remote_hash = Some(hash);
                        st.last_written_seq = Some(seq);
                        log::info("clip", format!("received text ({} bytes)", text.len()));
                    }
                }
            }
            SUB_DIB if !body.is_empty() && body.len() <= MAX_IMAGE_BYTES => {
                let hash = sha256(&[b"I", body]);
                if let Ok(seq) = platform::write_dib(body) {
                    let mut st = self.state.lock().unwrap();
                    st.last_remote_hash = Some(hash);
                    st.last_written_seq = Some(seq);
                    log::info("clip", format!("received image DIB ({} bytes)", body.len()));
                }
            }
            SUB_FILES_BEGIN => self.begin_files(body),
            SUB_FILES_END if body.len() == 8 => {
                let id = u64::from_be_bytes(body.try_into().unwrap());
                self.finish_files(id);
            }
            SUB_FILES_CANCEL if body.len() == 8 => {
                let id = u64::from_be_bytes(body.try_into().unwrap());
                let mut st = self.state.lock().unwrap();
                if st.incoming.as_ref().is_some_and(|t| t.id == id)
                    && let Some(inc) = st.incoming.take()
                {
                    let _ = fs::remove_dir_all(&inc.dir);
                    drop(st);
                    (self.progress)(TransferProgress {
                        dir: TransferDir::Receiving,
                        files: 0,
                        done_bytes: 0,
                        total_bytes: 0,
                        active: false,
                    });
                }
            }
            _ => {}
        }
    }

    fn begin_files(&self, body: &[u8]) {
        let Ok(meta) = serde_json::from_slice::<Value>(body) else { return };
        let Some(id) = meta["id"].as_u64() else { return };
        let Some(total) = meta["total"].as_u64().filter(|&t| t <= MAX_FILES_BYTES) else { return };
        let Some(entries_arr) = meta["entries"].as_array().filter(|a| a.len() <= MAX_FILES_COUNT) else { return };
        let Some(roots_arr) = meta["roots"].as_array() else { return };

        let root_base = staging_root();
        let _ = fs::create_dir_all(&root_base);
        prune_old_staging(&root_base);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let dir = root_base.join(format!("{stamp}-{id}"));
        if fs::create_dir_all(&dir).is_err() {
            return;
        }

        let mut roots = Vec::new();
        for r in roots_arr {
            if let Some(rel) = r.as_str().and_then(sanitize_rel_path) {
                roots.push(dir.join(rel));
            }
        }
        let mut files = Vec::with_capacity(entries_arr.len());
        let mut file_count = 0usize;
        for entry in entries_arr {
            let Some(rel) = entry["path"].as_str().and_then(sanitize_rel_path) else {
                files.push(None);
                continue;
            };
            let full = dir.join(rel);
            if entry["dir"].as_bool() == Some(true) {
                let _ = fs::create_dir_all(&full);
                files.push(None);
            } else {
                let size = entry["size"].as_u64().unwrap_or(0);
                if let Some(parent) = full.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let file = File::create(&full).ok();
                file_count += 1;
                files.push(Some(IncomingFile { path: full, expected: size, written: 0, file }));
            }
        }
        let drop_at = meta["drop"].as_array().and_then(|a| {
            let (x, y) = (a.first()?.as_f64()?, a.get(1)?.as_f64()?);
            Some([x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)])
        });
        log::info("clip", format!("receiving {file_count} file(s) ({total} bytes, drop={drop_at:?}) into {}", dir.display()));
        (self.notice)(tf("正在接收 {} 个文件…", &[&file_count]));
        (self.progress)(TransferProgress {
            dir: TransferDir::Receiving,
            files: file_count,
            done_bytes: 0,
            total_bytes: total,
            active: true,
        });
        self.state.lock().unwrap().incoming = Some(IncomingTransfer {
            id,
            dir,
            roots,
            files,
            file_count,
            done_bytes: 0,
            total_bytes: total,
            last_report: Instant::now(),
            drop_at,
        });
    }

    fn handle_chunk(&self, payload: &[u8]) {
        if payload.len() < 12 {
            return;
        }
        let id = u64::from_be_bytes(payload[0..8].try_into().unwrap());
        let index = u32::from_be_bytes(payload[8..12].try_into().unwrap()) as usize;
        let data = &payload[12..];
        let mut st = self.state.lock().unwrap();
        let Some(inc) = st.incoming.as_mut().filter(|t| t.id == id) else { return };
        let Some(Some(slot)) = inc.files.get_mut(index) else { return };
        if slot.written.saturating_add(data.len() as u64) > slot.expected + 1024 {
            return;
        }
        let mut report = None;
        if let Some(file) = slot.file.as_mut()
            && file.write_all(data).is_ok()
        {
            slot.written += data.len() as u64;
            inc.done_bytes = inc.done_bytes.saturating_add(data.len() as u64).min(inc.total_bytes);
            if inc.last_report.elapsed() >= Duration::from_millis(120) {
                inc.last_report = Instant::now();
                report = Some(TransferProgress {
                    dir: TransferDir::Receiving,
                    files: inc.file_count,
                    done_bytes: inc.done_bytes,
                    total_bytes: inc.total_bytes,
                    active: true,
                });
            }
        }
        drop(st);
        if let Some(p) = report {
            (self.progress)(p);
        }
    }

    fn finish_files(&self, id: u64) {
        let mut st = self.state.lock().unwrap();
        let Some(mut inc) = st.incoming.take().filter(|t| t.id == id) else { return };
        for slot in inc.files.iter_mut().flatten() {
            if let Some(mut f) = slot.file.take() {
                let _ = f.flush();
            }
            if slot.written != slot.expected {
                log::warn("clip", format!("incomplete file {}: {}/{}", slot.path.display(), slot.written, slot.expected));
            }
        }
        let roots: Vec<PathBuf> = inc.roots.into_iter().filter(|p| p.exists()).collect();
        if roots.is_empty() {
            let _ = fs::remove_dir_all(&inc.dir);
            drop(st);
            (self.progress)(TransferProgress { dir: TransferDir::Receiving, files: 0, done_bytes: 0, total_bytes: 0, active: false });
            return;
        }
        let drop_at = inc.drop_at;
        let hash = item_hash(&ClipItem::Files(roots.clone()));
        if let Ok(seq) = platform::write_files(&roots) {
            st.last_remote_hash = Some(hash);
            st.last_written_seq = Some(seq);
            log::info("clip", format!("staged {} file(s) ({} bytes) to clipboard", inc.file_count, inc.total_bytes));
            drop(st);
            (self.progress)(TransferProgress {
                dir: TransferDir::Receiving,
                files: inc.file_count,
                done_bytes: inc.total_bytes,
                total_bytes: inc.total_bytes,
                active: false,
            });
            if let (Some(at), Some(action)) = (drop_at, &self.on_drop) {
                action(at);
                (self.notice)(tf("已拖入 {} 个文件", &[&inc.file_count]));
            } else {
                (self.notice)(tf("已同步 {} 个文件，可直接粘贴", &[&inc.file_count]));
            }
        } else {
            drop(st);
            (self.progress)(TransferProgress { dir: TransferDir::Receiving, files: 0, done_bytes: 0, total_bytes: 0, active: false });
        }
    }
}

impl Drop for Sync {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.upload_gen.fetch_add(1, Ordering::SeqCst);
        let _ = &self.outlet;
        if let Some(h) = self.watcher.take() {
            let _ = h.join();
        }
    }
}

fn watch_loop(
    outlet: Outlet,
    state: Arc<Mutex<State>>,
    upload_gen: Arc<AtomicU64>,
    stopping: Arc<AtomicBool>,
    push_initial: bool,
    notice: Notice,
    progress: ProgressCb,
) {
    let mut last_seq = platform::sequence();
    let mut last_sent_hash: Option<[u8; 32]> = None;

    // 刚连上时（观看端）主动同步一次当前剪贴板里的文本/图片，方便连上直接 Ctrl+V
    if push_initial
        && let Some(item) = platform::read()
        && !matches!(item, ClipItem::Files(_))
    {
        let h = item_hash(&item);
        last_sent_hash = Some(h);
        send_item(&outlet, item, &upload_gen, &stopping, &notice, &progress);
    }

    while !stopping.load(Ordering::SeqCst) && !outlet.is_closed() {
        thread::sleep(Duration::from_millis(180));
        if stopping.load(Ordering::SeqCst) || outlet.is_closed() {
            break;
        }
        let seq = platform::sequence();
        if seq == last_seq {
            continue;
        }
        last_seq = seq;
        {
            let st = state.lock().unwrap();
            if st.last_written_seq == Some(seq) {
                continue; // 刚刚是自己写入的远程剪贴板，绝不回传
            }
        }
        let Some(item) = platform::read() else { continue };
        let h = item_hash(&item);
        {
            let st = state.lock().unwrap();
            if st.last_remote_hash == Some(h) || last_sent_hash == Some(h) {
                continue;
            }
        }
        last_sent_hash = Some(h);
        send_item(&outlet, item, &upload_gen, &stopping, &notice, &progress);
    }
}

fn send_item(
    outlet: &Outlet,
    item: ClipItem,
    upload_gen: &Arc<AtomicU64>,
    stopping: &Arc<AtomicBool>,
    notice: &Notice,
    progress: &ProgressCb,
) {
    match item {
        ClipItem::Text(text) if text.len() <= MAX_TEXT_BYTES => {
            let mut pkt = Vec::with_capacity(1 + text.len());
            pkt.push(SUB_TEXT);
            pkt.extend_from_slice(text.as_bytes());
            outlet.send(b'C', &pkt);
            log::info("clip", format!("sent text ({} bytes)", text.len()));
        }
        ClipItem::Dib(dib) if dib.len() <= MAX_IMAGE_BYTES => {
            let mut pkt = Vec::with_capacity(1 + dib.len());
            pkt.push(SUB_DIB);
            pkt.extend_from_slice(&dib);
            outlet.send_bulk(b'C', &pkt);
            log::info("clip", format!("sent image DIB ({} bytes)", dib.len()));
        }
        ClipItem::Files(paths) => {
            send_files_async(outlet, paths, None, upload_gen, stopping, notice, progress);
        }
        _ => {}
    }
}

fn send_files_async(
    outlet: &Outlet,
    paths: Vec<PathBuf>,
    drop_at: Option<[f64; 2]>,
    upload_gen: &Arc<AtomicU64>,
    stopping: &Arc<AtomicBool>,
    notice: &Notice,
    progress: &ProgressCb,
) {
    let id = upload_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let (outlet, upload_gen, stopping, notice, progress) =
        (outlet.clone(), upload_gen.clone(), stopping.clone(), notice.clone(), progress.clone());
    thread::spawn(move || {
        match collect_files(&paths) {
            Ok((roots, entries, total)) if !entries.is_empty() => {
                let file_count = entries.iter().filter(|e| !e.dir).count();
                log::info("clip", format!("sending {file_count} file(s) ({total} bytes, drop={drop_at:?})"));
                (notice)(tf("正在同步 {} 个文件…", &[&file_count]));
                (progress)(TransferProgress {
                    dir: TransferDir::Sending,
                    files: file_count,
                    done_bytes: 0,
                    total_bytes: total,
                    active: true,
                });
                let meta_entries: Vec<Value> = entries
                    .iter()
                    .map(|e| json!({"path": e.rel, "dir": e.dir, "size": e.size}))
                    .collect();
                let mut meta = json!({"id": id, "roots": roots, "entries": meta_entries, "total": total});
                if let Some(at) = drop_at {
                    meta["drop"] = json!(at);
                }
                let meta = meta.to_string();
                let mut begin = Vec::with_capacity(1 + meta.len());
                begin.push(SUB_FILES_BEGIN);
                begin.extend_from_slice(meta.as_bytes());
                outlet.send(b'C', &begin);

                let mut buf = vec![0u8; CHUNK_SIZE];
                let mut sent_bytes: u64 = 0;
                let mut last_report = Instant::now();
                for (index, entry) in entries.iter().enumerate() {
                    if entry.dir {
                        continue;
                    }
                    let Ok(mut file) = File::open(&entry.src) else { continue };
                    loop {
                        if stopping.load(Ordering::SeqCst)
                            || outlet.is_closed()
                            || upload_gen.load(Ordering::SeqCst) != id
                        {
                            (progress)(TransferProgress {
                                dir: TransferDir::Sending,
                                files: file_count,
                                done_bytes: sent_bytes,
                                total_bytes: total,
                                active: false,
                            });
                            return;
                        }
                        while outlet.bulk_queued() > 32
                            && !stopping.load(Ordering::SeqCst)
                            && !outlet.is_closed()
                        {
                            thread::sleep(Duration::from_millis(5));
                        }
                        let Ok(n) = file.read(&mut buf) else { break };
                        if n == 0 {
                            break;
                        }
                        let mut chunk = Vec::with_capacity(12 + n);
                        chunk.extend_from_slice(&id.to_be_bytes());
                        chunk.extend_from_slice(&(index as u32).to_be_bytes());
                        chunk.extend_from_slice(&buf[..n]);
                        outlet.send_bulk(b'D', &chunk);
                        sent_bytes = sent_bytes.saturating_add(n as u64).min(total);
                        if last_report.elapsed() >= Duration::from_millis(120) {
                            last_report = Instant::now();
                            (progress)(TransferProgress {
                                dir: TransferDir::Sending,
                                files: file_count,
                                done_bytes: sent_bytes,
                                total_bytes: total,
                                active: true,
                            });
                        }
                    }
                }
                if !stopping.load(Ordering::SeqCst)
                    && !outlet.is_closed()
                    && upload_gen.load(Ordering::SeqCst) == id
                {
                    let mut end = Vec::with_capacity(9);
                    end.push(SUB_FILES_END);
                    end.extend_from_slice(&id.to_be_bytes());
                    outlet.send_bulk(b'C', &end);
                    log::info("clip", format!("finished sending {file_count} file(s)"));
                    (progress)(TransferProgress {
                        dir: TransferDir::Sending,
                        files: file_count,
                        done_bytes: total,
                        total_bytes: total,
                        active: false,
                    });
                    if drop_at.is_some() {
                        (notice)(tf("已拖入 {} 个文件", &[&file_count]));
                    } else {
                        (notice)(tf("已同步 {} 个文件，可直接粘贴", &[&file_count]));
                    }
                } else {
                    (progress)(TransferProgress { dir: TransferDir::Sending, files: 0, done_bytes: 0, total_bytes: 0, active: false });
                }
            }
            Ok(_) => {}
            Err(err) => {
                log::warn("clip", format!("skipped file copy sync: {err}"));
            }
        }
    });
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, POINT};
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
    use windows::core::BOOL;

    const CF_DIB: u32 = 8;
    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;

    struct Guard;
    impl Guard {
        fn open() -> Option<Self> {
            for _ in 0..5 {
                if unsafe { OpenClipboard(None) }.is_ok() {
                    return Some(Self);
                }
                thread::sleep(Duration::from_millis(10));
            }
            None
        }
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }

    pub fn sequence() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn read() -> Option<ClipItem> {
        let _guard = Guard::open()?;
        unsafe {
            // 优先检查文件列表（CF_HDROP），其次文本（CF_UNICODETEXT），最后图片（CF_DIB）
            if IsClipboardFormatAvailable(CF_HDROP).is_ok()
                && let Ok(handle) = GetClipboardData(CF_HDROP)
            {
                let hdrop = HDROP(handle.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                if count > 0 && count <= MAX_FILES_COUNT as u32 {
                    let mut paths = Vec::with_capacity(count as usize);
                    for i in 0..count {
                        let len = DragQueryFileW(hdrop, i, None);
                        if len > 0 {
                            let mut buf = vec![0u16; len as usize + 1];
                            let got = DragQueryFileW(hdrop, i, Some(&mut buf));
                            if got > 0 {
                                paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..got as usize])));
                            }
                        }
                    }
                    if !paths.is_empty() {
                        return Some(ClipItem::Files(paths));
                    }
                }
            }
            if IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok()
                && let Ok(handle) = GetClipboardData(CF_UNICODETEXT)
            {
                let hmem = HGLOBAL(handle.0);
                let size = GlobalSize(hmem);
                let ptr = GlobalLock(hmem) as *const u16;
                if !ptr.is_null() && size >= 2 {
                    let slice = std::slice::from_raw_parts(ptr, (size / 2).min(MAX_TEXT_BYTES));
                    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                    let text = String::from_utf16_lossy(&slice[..len]);
                    let _ = GlobalUnlock(hmem);
                    if !text.is_empty() {
                        return Some(ClipItem::Text(text));
                    }
                } else if !ptr.is_null() {
                    let _ = GlobalUnlock(hmem);
                }
            }
            if IsClipboardFormatAvailable(CF_DIB).is_ok()
                && let Ok(handle) = GetClipboardData(CF_DIB)
            {
                let hmem = HGLOBAL(handle.0);
                let size = GlobalSize(hmem);
                let ptr = GlobalLock(hmem) as *const u8;
                if !ptr.is_null() && size > 40 && size <= MAX_IMAGE_BYTES {
                    let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                    let _ = GlobalUnlock(hmem);
                    return Some(ClipItem::Dib(bytes));
                } else if !ptr.is_null() {
                    let _ = GlobalUnlock(hmem);
                }
            }
        }
        None
    }

    unsafe fn set_raw(format: u32, bytes: &[u8]) -> Result<u32, ()> {
        let _guard = Guard::open().ok_or(())?;
        unsafe {
            EmptyClipboard().map_err(|_| ())?;
            let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).map_err(|_| ())?;
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                return Err(());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
            let _ = GlobalUnlock(hmem);
            if SetClipboardData(format, Some(HANDLE(hmem.0))).is_err() {
                let _ = GlobalFree(Some(hmem));
                return Err(());
            }
            Ok(GetClipboardSequenceNumber())
        }
    }

    pub fn write_text(text: &str) -> Result<u32, ()> {
        let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(std::iter::once(0)).collect();
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
        unsafe { set_raw(CF_UNICODETEXT, bytes) }
    }

    pub fn write_dib(dib: &[u8]) -> Result<u32, ()> {
        unsafe { set_raw(CF_DIB, dib) }
    }

    pub fn write_files(paths: &[PathBuf]) -> Result<u32, ()> {
        let header_size = size_of::<DROPFILES>();
        let mut wide: Vec<u16> = Vec::new();
        for p in paths {
            wide.extend(p.as_os_str().encode_wide());
            wide.push(0);
        }
        wide.push(0); // 双空字符结尾
        let mut buf = vec![0u8; header_size + wide.len() * 2];
        let df = DROPFILES {
            pFiles: header_size as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        unsafe {
            std::ptr::copy_nonoverlapping((&raw const df).cast::<u8>(), buf.as_mut_ptr(), header_size);
            std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), buf.as_mut_ptr().add(header_size), wide.len() * 2);
            set_raw(CF_HDROP, &buf)
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;
    pub fn sequence() -> u32 {
        0
    }
    pub fn read() -> Option<ClipItem> {
        None
    }
    pub fn write_text(_text: &str) -> Result<u32, ()> {
        Err(())
    }
    pub fn write_dib(_dib: &[u8]) -> Result<u32, ()> {
        Err(())
    }
    pub fn write_files(_paths: &[PathBuf]) -> Result<u32, ()> {
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_relative_paths() {
        for bad in ["", "../secret.txt", "a/../../b", "/etc/passwd", "\\windows\\win.ini", "C:\\foo", "a/b\0c", "./a"] {
            assert!(sanitize_rel_path(bad).is_none(), "should reject {bad:?}");
        }
        assert_eq!(sanitize_rel_path("folder/sub/file.txt"), Some(PathBuf::from("folder").join("sub").join("file.txt")));
    }

    #[test]
    fn collects_nested_folder_entries() {
        let dir = std::env::temp_dir().join(format!("shibaflip-clip-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("pkg").join("sub")).unwrap();
        fs::write(dir.join("pkg").join("a.txt"), b"hello").unwrap();
        fs::write(dir.join("pkg").join("sub").join("b.bin"), b"1234567890").unwrap();
        let (roots, entries, total) = collect_files(&[dir.join("pkg")]).unwrap();
        assert_eq!(roots, ["pkg"]);
        assert_eq!(total, 15);
        assert!(entries.iter().any(|e| e.rel == "pkg/a.txt" && !e.dir && e.size == 5));
        assert!(entries.iter().any(|e| e.rel == "pkg/sub/b.bin" && !e.dir && e.size == 10));
        let _ = fs::remove_dir_all(&dir);
    }
}
