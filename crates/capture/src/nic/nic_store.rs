use crate::types::{NicConnSummary, PacketData};
use mercury_core::Context;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const DEFAULT_NIC_SESSION_MAX_BYTES: i64 = 2i64 << 30; // 2 GiB
pub const MAX_NIC_PACKETS: usize = 200_000;

struct FrameFile {
    path: PathBuf,
    writer: File,
    bytes: i64,
    frames: i64,
    max_bytes: i64,
    write_stopped: bool,
    last_error: String,
}

pub struct NicDiskStore {
    root: PathBuf,
    db: Result<Mutex<Connection>, String>,
    frame_file: Mutex<Option<FrameFile>>,
    session_name: Mutex<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NicSessionStats {
    pub bytes: i64,
    pub frames: i64,
    pub max_bytes: i64,
    pub write_stopped: bool,
    pub last_error: String,
}

impl NicDiskStore {
    pub fn open(ctx: &Context) -> Self {
        let root = ctx.data_dir.join("nic-sessions-v2");
        let db = fs::create_dir_all(&root)
            .map_err(|e| format!("创建网卡存储目录失败: {e}"))
            .and_then(|()| init_nic_db(&root.join("index.db")))
            .map(Mutex::new);
        Self {
            root,
            db,
            frame_file: Mutex::new(None),
            session_name: Mutex::new(String::new()),
        }
    }

    pub fn ensure_session(&self) -> Result<(), String> {
        if self.frame_file.lock().is_some() {
            return Ok(());
        }
        let conn = self.db.as_ref().map_err(Clone::clone)?.lock();
        let mut ff = self.frame_file.lock();
        if ff.is_some() {
            return Ok(());
        }
        // An old frame file may be only temporarily unavailable. Never replace
        // its index with a new session unless the user explicitly clears it.
        if conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM nic_meta WHERE key='session')",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|e| format!("读取网卡会话失败: {e}"))?
        {
            return Err("无法恢复现有网卡会话，请检查帧文件并重启，或手动清空会话".into());
        }
        drop(conn);
        let name = format!("sess-{}", Uuid::new_v4().simple());
        let sess_dir = self.root.join(&name);
        fs::create_dir_all(&sess_dir).map_err(|e| format!("创建网卡会话目录失败: {e}"))?;
        let path = sess_dir.join("frames.bin");
        let writer = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("打开 frames.bin 失败: {e}"))?;
        let bytes = writer.metadata().map(|m| m.len() as i64).unwrap_or(0);
        *self.session_name.lock() = name;
        *ff = Some(FrameFile {
            path,
            writer,
            bytes,
            frames: 0,
            max_bytes: DEFAULT_NIC_SESSION_MAX_BYTES,
            write_stopped: false,
            last_error: String::new(),
        });
        Ok(())
    }

    /// Append a frame into `frames.bin`: `[u32 len][bytes]`. Returns the starting file offset.
    pub fn append_frame(&self, frame: &[u8]) -> Result<i64, String> {
        self.ensure_session()?;
        let mut guard = self.frame_file.lock();
        let ff = guard
            .as_mut()
            .ok_or_else(|| "会话文件未初始化".to_owned())?;
        if ff.write_stopped {
            return Err(ff.last_error.clone());
        }
        let record_len = 4 + frame.len() as i64;
        if ff.bytes + record_len > ff.max_bytes {
            ff.write_stopped = true;
            ff.last_error = "网卡会话文件已达 2 GiB 上限，停止写入新帧".into();
            return Err(ff.last_error.clone());
        }
        let offset = ff.bytes;
        let len_bytes = (frame.len() as u32).to_le_bytes();
        if let Err(e) = ff
            .writer
            .write_all(&len_bytes)
            .and_then(|()| ff.writer.write_all(frame))
        {
            ff.write_stopped = true;
            ff.last_error = format!("写入帧数据失败: {e}");
            return Err(ff.last_error.clone());
        }
        ff.bytes += record_len;
        ff.frames += 1;
        Ok(offset)
    }

    pub fn read_frame(&self, offset: i64) -> Result<Vec<u8>, String> {
        let path = {
            let guard = self.frame_file.lock();
            let ff = guard.as_ref().ok_or_else(|| "无活跃网卡会话".to_owned())?;
            ff.path.clone()
        };
        let mut f = File::open(&path).map_err(|e| format!("打开 frames.bin 失败: {e}"))?;
        f.seek(SeekFrom::Start(offset.max(0) as u64))
            .map_err(|e| format!("定位帧偏移失败: {e}"))?;
        let mut len_buf = [0u8; 4];
        f.read_exact(&mut len_buf)
            .map_err(|e| format!("读取帧长度失败: {e}"))?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if len > 16 << 20 {
            return Err(format!("帧长度异常: {len}"));
        }
        let mut data = vec![0u8; len];
        f.read_exact(&mut data)
            .map_err(|e| format!("读取帧载荷失败: {e}"))?;
        Ok(data)
    }

    pub fn flush(&self) -> Result<(), String> {
        if let Some(ff) = self.frame_file.lock().as_mut() {
            ff.writer
                .flush()
                .map_err(|e| format!("刷新网卡帧文件失败: {e}"))?;
        }
        Ok(())
    }

    pub fn stats(&self) -> NicSessionStats {
        let guard = self.frame_file.lock();
        match guard.as_ref() {
            Some(ff) => NicSessionStats {
                bytes: ff.bytes,
                frames: ff.frames,
                max_bytes: ff.max_bytes,
                write_stopped: ff.write_stopped,
                last_error: ff.last_error.clone(),
            },
            None => NicSessionStats {
                max_bytes: DEFAULT_NIC_SESSION_MAX_BYTES,
                ..Default::default()
            },
        }
    }

    /// Commit the appended packet metadata and affected connection summaries together.
    pub fn save_index(
        &self,
        packets: &[PacketData],
        conns: &[NicConnSummary],
    ) -> Result<(), String> {
        let sess_name = self.session_name.lock().clone();
        if sess_name.is_empty() {
            return Err("没有可保存的网卡会话".into());
        }
        let mut conn = self.db.as_ref().map_err(Clone::clone)?.lock();
        let tx = conn
            .transaction()
            .map_err(|e| format!("开启事务失败: {e}"))?;
        let old: Option<String> = tx
            .query_row("SELECT val FROM nic_meta WHERE key='session'", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|e| format!("读取网卡会话失败: {e}"))?;
        if let Some(old) = old {
            if old != sess_name {
                return Err("网卡会话已变更，停止写入旧会话索引".into());
            }
        } else {
            tx.execute(
                "INSERT INTO nic_meta (key, val) VALUES ('session', ?1)",
                params![sess_name],
            )
            .map_err(|e| format!("保存网卡会话失败: {e}"))?;
        }
        {
            let mut stmt = tx
                .prepare("INSERT INTO nic_packets (id, seq, json) VALUES (?1, ?2, ?3)")
                .map_err(|e| e.to_string())?;
            for p in packets {
                let seq = i64::try_from(p.capture_seq).map_err(|_| "网卡包序号超出范围")?;
                let json = serde_json::to_vec(p).map_err(|e| format!("序列化网卡包失败: {e}"))?;
                stmt.execute(params![p.id, seq, json])
                    .map_err(|e| format!("保存网卡包失败: {e}"))?;
            }
        }
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO nic_conns (key, json) VALUES (?1, ?2)
                          ON CONFLICT(key) DO UPDATE SET json=excluded.json",
                )
                .map_err(|e| e.to_string())?;
            for c in conns {
                let json = serde_json::to_vec(c).map_err(|e| format!("序列化网卡连接失败: {e}"))?;
                stmt.execute(params![c.key, json])
                    .map_err(|e| format!("保存网卡连接失败: {e}"))?;
            }
        }
        tx.commit().map_err(|e| format!("提交网卡索引失败: {e}"))?;
        Ok(())
    }

    pub fn restore_index(&self) -> (Vec<PacketData>, Vec<NicConnSummary>) {
        let Ok(db) = &self.db else {
            return (Vec::new(), Vec::new());
        };
        let conn = db.lock();
        let sess_name: Option<String> = conn
            .query_row(
                "SELECT val FROM nic_meta WHERE key = 'session'",
                [],
                |row| row.get(0),
            )
            .ok();
        let Some(sess_name) = sess_name else {
            return (Vec::new(), Vec::new());
        };
        let frames_path = self.root.join(&sess_name).join("frames.bin");
        if !frames_path.is_file() {
            return (Vec::new(), Vec::new());
        }
        if let Ok(writer) = OpenOptions::new()
            .read(true)
            .append(true)
            .open(&frames_path)
        {
            let bytes = writer.metadata().map(|m| m.len() as i64).unwrap_or(0);
            *self.session_name.lock() = sess_name;
            *self.frame_file.lock() = Some(FrameFile {
                path: frames_path,
                writer,
                bytes,
                frames: 0,
                max_bytes: DEFAULT_NIC_SESSION_MAX_BYTES,
                write_stopped: false,
                last_error: String::new(),
            });
        } else {
            return (Vec::new(), Vec::new());
        }

        let mut packets = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT json FROM nic_packets ORDER BY seq ASC")
            && let Ok(rows) = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))
        {
            for blob in rows.flatten() {
                if let Ok(pkt) = serde_json::from_slice::<PacketData>(&blob) {
                    packets.push(pkt);
                }
            }
        }
        if let Some(ff) = self.frame_file.lock().as_mut() {
            ff.frames = packets.len() as i64;
        }

        let mut conns = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT json FROM nic_conns")
            && let Ok(rows) = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))
        {
            for blob in rows.flatten() {
                if let Ok(c) = serde_json::from_slice::<NicConnSummary>(&blob) {
                    conns.push(c);
                }
            }
        }
        (packets, conns)
    }

    pub fn reset(&self) -> Result<(), String> {
        {
            let mut conn = self.db.as_ref().map_err(Clone::clone)?.lock();
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            tx.execute_batch(
                "DELETE FROM nic_meta; DELETE FROM nic_packets; DELETE FROM nic_conns;",
            )
            .map_err(|e| format!("清空网卡索引失败: {e}"))?;
            tx.commit().map_err(|e| e.to_string())?;
        }
        *self.frame_file.lock() = None;
        self.session_name.lock().clear();
        // Clean up old session directories
        if let Ok(entries) = fs::read_dir(&self.root) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with("sess-")
                    && e.file_type().is_ok_and(|t| t.is_dir())
                {
                    let _ = fs::remove_dir_all(e.path());
                }
            }
        }
        Ok(())
    }
}

fn init_nic_db(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS nic_meta (key TEXT PRIMARY KEY, val TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS nic_packets (id TEXT PRIMARY KEY, seq INTEGER NOT NULL, json BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS nic_conns (key TEXT PRIMARY KEY, json BLOB NOT NULL);",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_writes_preserve_the_original_io_error_or_quota_reason() {
        for quota in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let disk = NicDiskStore::open(&Context::new(dir.path().to_owned()));
            disk.ensure_session().unwrap();
            {
                let mut guard = disk.frame_file.lock();
                let file = guard.as_mut().unwrap();
                if quota {
                    file.max_bytes = 1;
                } else {
                    file.writer = File::open(&file.path).unwrap(); // read-only
                }
            }
            let first = disk.append_frame(&[42]).unwrap_err();
            assert_eq!(first.contains("2 GiB"), quota);
            assert_eq!(first.contains("写入帧数据失败"), !quota);
            assert_eq!(disk.append_frame(&[43]).unwrap_err(), first);
            assert!(disk.stats().write_stopped);
            assert_eq!(disk.stats().last_error, first);
            assert_eq!(disk.stats().frames, 0);
        }
    }
}
