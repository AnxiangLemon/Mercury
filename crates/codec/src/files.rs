use crate::{hashes::Digests, scan};
use mercury_core::Context;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

struct Task {
    id: Option<String>,
    cancelled: AtomicBool,
}
type Job = Mutex<Option<Arc<Task>>>;
static HASH: Job = Mutex::new(None);
static SCAN: Job = Mutex::new(None);

fn cancel(job: &Job, id: Option<&str>) -> Result<Value, String> {
    if let Some(task) = job.lock().map_err(|e| e.to_string())?.as_ref()
        && (id.is_none() || task.id.as_deref() == id)
    {
        task.cancelled.store(true, Ordering::Relaxed);
    }
    Ok(Value::Null)
}
pub fn cancel_hash(id: Option<&str>) -> Result<Value, String> {
    cancel(&HASH, id)
}
pub fn cancel_scan(id: Option<&str>) -> Result<Value, String> {
    cancel(&SCAN, id)
}

struct Input {
    file: File,
    path: String,
    name: String,
    total: u64,
}

impl Input {
    fn open(ctx: &Context, path: &str) -> Result<Self, String> {
        let src = Path::new(path);
        if !ctx.can_read(src) {
            return Err("请通过文件对话框或拖放选择待读取的文件".into());
        }
        let file = File::open(src).map_err(|e| e.to_string())?;
        let total = file.metadata().map_err(|e| e.to_string())?.len();
        let name = src
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            file,
            path: path.to_owned(),
            name,
            total,
        })
    }

    fn percent(&self, n: u64) -> f64 {
        if self.total == 0 {
            100.0
        } else {
            (n as f64 * 100.0 / self.total as f64).min(100.0)
        }
    }
}

fn start(
    slot: &'static Job,
    ctx: &Context,
    path: &str,
    prefix: &'static str,
    id: Option<&str>,
    work: impl FnOnce(&mut Input, &AtomicBool, &dyn Fn(Value)) -> Result<Value, String> + Send + 'static,
) -> Result<Value, String> {
    let mut input = Input::open(ctx, path)?;
    let token = Arc::new(Task {
        id: id.map(str::to_owned),
        cancelled: AtomicBool::new(false),
    });
    let mut lock = slot.lock().map_err(|e| e.to_string())?;
    let ctx = ctx.clone();
    let active = token.clone();
    thread::Builder::new()
        .name(prefix.to_string())
        .spawn(move || {
            let progress = |mut v: Value| {
                if !active.cancelled.load(Ordering::Relaxed) {
                    if let Some(id) = &active.id {
                        v["jobId"] = id.as_str().into();
                    }
                    ctx.emit(&format!("{prefix}-progress"), v)
                }
            };
            let mut result = work(&mut input, &active.cancelled, &progress)
                .unwrap_or_else(|error| json!({"error":error}));
            let mut current = slot.lock().unwrap_or_else(|e| e.into_inner());
            if !current
                .as_ref()
                .is_some_and(|now| Arc::ptr_eq(now, &active))
            {
                return;
            }
            *current = None;
            drop(current);
            if let Some(id) = &active.id {
                result["jobId"] = id.as_str().into();
            }
            result["cancelled"] = active.cancelled.load(Ordering::Relaxed).into();
            result["path"] = input.path.into();
            result["fileName"] = input.name.into();
            result["size"] = input.total.into();
            ctx.emit(&format!("{prefix}-done"), result);
        })
        .map_err(|e| e.to_string())?;
    if let Some(previous) = lock.replace(token) {
        previous.cancelled.store(true, Ordering::Relaxed);
    }
    Ok(Value::Null)
}

pub fn start_hash(ctx: &Context, path: &str, id: Option<&str>) -> Result<Value, String> {
    start(
        &HASH,
        ctx,
        path,
        "file-hash",
        id,
        |input, cancel, progress| {
            let mut digests = Digests::new();
            let mut buf = vec![0; 1 << 20];
            let mut read = 0;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(json!({}));
                }
                progress(
                    json!({"fileName":input.name,"percent":input.percent(read),"read":read,"total":input.total}),
                );
                let n = input.file.read(&mut buf).map_err(|e| e.to_string())?;
                if read + n as u64 > input.total || (n == 0 && read != input.total) {
                    return Err("计算期间文件大小发生变化，请重新计算".into());
                }
                if n == 0 {
                    break;
                }
                digests.update(&buf[..n]);
                read += n as u64;
            }
            Ok(digests.finish())
        },
    )
}

pub fn start_scan(
    ctx: &Context,
    path: &str,
    pattern: &str,
    flags: &str,
    id: Option<&str>,
) -> Result<Value, String> {
    let re = scan::compile(pattern, flags)?;
    start(
        &SCAN,
        ctx,
        path,
        "regex-file",
        id,
        move |input, cancel, progress| {
            let warning = scan::warning(input.total);
            let mut matches = Vec::new();
            // A row can contain many overlapping captures. Bound the total
            // preview as well as each individual displayed string.
            let mut budget = 8usize << 20;
            let mut last = Instant::now();
            let count = scan::scan(
                &input.file,
                input.total,
                &re,
                cancel,
                |m| {
                    if matches.len() < scan::PREVIEW_ROWS && budget != 0 {
                        if let Some(remaining) = budget.checked_sub(m.preview_size()) {
                            matches.push(m.preview());
                            budget = remaining;
                        } else {
                            budget = 0;
                        }
                    }
                    Ok(())
                },
                |read, count| {
                    let finished = read >= input.total || (!re.global && count > 0);
                    if finished || last.elapsed() >= Duration::from_millis(150) {
                        let percent = if finished { 100.0 } else { input.percent(read) };
                        progress(json!({
                            "path":input.path,"fileName":input.name,"scanned":read,"total":input.total,
                            "percent":percent,"matchCount":count,"truncated":count>scan::PREVIEW_ROWS as u64,
                            "warning":warning
                        }));
                        last = Instant::now();
                    }
                },
            )?;
            Ok(
                json!({"engine":"Rust regex","matchCount":count,"truncated":count>matches.len() as u64,"matches":matches,"warning":warning}),
            )
        },
    )
}

pub fn export(
    ctx: &Context,
    path: &str,
    pattern: &str,
    flags: &str,
    out: &str,
) -> Result<Value, String> {
    let dest = Path::new(out);
    if !ctx.can_write(dest) {
        return Err("请通过保存对话框选择导出路径".into());
    }
    let input = Input::open(ctx, path)?;
    if dest.exists() && dest.canonicalize().ok() == Path::new(path).canonicalize().ok() {
        return Err("导出文件不能覆盖输入文件".into());
    }
    let re = scan::compile(pattern, flags)?;
    let mut temp = tempfile::NamedTempFile::new_in(dest.parent().ok_or("导出路径无效")?)
        .map_err(|e| e.to_string())?;
    let mut writer = csv::Writer::from_writer(&mut temp);
    writer
        .write_record(["index", "length", "match", "groups_json"])
        .map_err(|e| e.to_string())?;
    let count = scan::scan(
        input.file,
        input.total,
        &re,
        &AtomicBool::new(false),
        |m| {
            if m.groups().map(|group| group.len()).sum::<usize>() > 32 << 20 {
                return Err("单条匹配的捕获组总量超过 32 MiB".into());
            }
            let text = m.display(m.text());
            let groups = m.groups().map(|s| m.display(s)).collect::<Vec<_>>();
            let groups = serde_json::to_string(&groups).map_err(|e| e.to_string())?;
            writer
                .serialize((m.offset, m.text().len(), text, groups))
                .map_err(|e| e.to_string())
        },
        |_, _| {},
    )?;
    writer.flush().map_err(|e| e.to_string())?;
    drop(writer);
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    temp.persist(dest).map_err(|e| e.to_string())?;
    let mut message = format!("已导出 {count} 条匹配到 {out}");
    let warning = scan::warning(input.total);
    if !warning.is_empty() {
        message.push('\n');
        message.push_str(warning);
    }
    Ok(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::mpsc};

    // The GUI exposes a single scan slot. Keep asynchronous tests from cancelling each other.
    static SCAN_TEST: Mutex<()> = Mutex::new(());

    fn done(rx: &mpsc::Receiver<(String, Value)>, prefix: &str) -> Value {
        let mut last = 0.0;
        loop {
            let (event, data) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            if event == format!("{prefix}-done") {
                assert!(data.get("error").is_none(), "{data}");
                if data["cancelled"] == false {
                    assert_eq!(last, 100.);
                }
                return data;
            }
            assert_eq!(event, format!("{prefix}-progress"));
            if prefix == "regex-file" {
                assert_eq!(
                    data["warning"],
                    scan::warning(data["total"].as_u64().unwrap())
                );
            }
            let percent = data["percent"].as_f64().unwrap();
            assert!((last..=100.).contains(&percent));
            last = percent;
        }
    }

    #[test]
    fn file_hash_events_cancellation_and_authorization() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("测试.txt");
        fs::write(&path, b"abc").unwrap();
        let file = path.to_str().unwrap();
        let (tx, rx) = mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |name, v| {
            tx.send((name.to_owned(), v)).unwrap();
        });
        assert!(start_hash(&ctx, file, None).is_err());
        ctx.allow_read(&path);
        crate::dispatch("StartFileHash", &[json!(file)], &ctx).unwrap();
        let result = done(&rx, "file-hash");
        assert!(result.get("jobId").is_none());
        assert_eq!(result["fileName"], "测试.txt");
        assert_eq!(result["size"], 3);
        assert_eq!(result["cancelled"], false);
        assert_eq!(result["md5"], "900150983cd24fb0d6963f7d28e17f72");
        fs::write(&path, b"").unwrap();
        start_hash(&ctx, file, None).unwrap();
        let result = done(&rx, "file-hash");
        assert_eq!(result["size"], 0);
        assert_eq!(result["md5"], "d41d8cd98f00b204e9800998ecf8427e");
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.with_emitter(move |event, v| {
            if event == "file-hash-progress" {
                cancel_hash(Some("current")).unwrap();
            }
            tx.send((event.to_owned(), v)).unwrap();
        });
        crate::dispatch("StartFileHash", &[json!(file), json!("current")], &ctx).unwrap();
        let result = done(&rx, "file-hash");
        assert_eq!(result["cancelled"], true);
        assert_eq!(result["jobId"], "current");
        start_hash(&ctx, file, Some("next")).unwrap();
        assert_eq!(done(&rx, "file-hash")["cancelled"], false);
        cancel_hash(None).unwrap();
    }

    #[test]
    fn byte_mode_csv_and_preview_keep_non_utf8_matches_and_groups() {
        let _slot = SCAN_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("binary.dat");
        let dst = dir.path().join("binary.csv");
        fs::write(&src, [0xff, b'Q']).unwrap();
        let path = src.to_str().unwrap();
        let (tx, rx) = mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |event, v| {
            tx.send((event.to_owned(), v)).unwrap();
        });
        ctx.allow_read(&src);
        ctx.allow_write(&dst);
        crate::dispatch(
            "StartRegexFileScan",
            &[json!(path), json!("(.)"), json!("gb"), json!("binary")],
            &ctx,
        )
        .unwrap();
        let result = done(&rx, "regex-file");
        assert_eq!(result["jobId"], "binary");
        assert_eq!(result["matchCount"], 2);
        export(&ctx, path, "(.)", "gb", dst.to_str().unwrap()).unwrap();
        let rows = csv::Reader::from_path(&dst)
            .unwrap()
            .records()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows.len(), 2);
        for (i, expected) in ["hex:ff", "Q"].iter().enumerate() {
            assert_eq!(result["matches"][i]["match"], *expected);
            assert_eq!(result["matches"][i]["groups"], json!([expected]));
            assert_eq!(&rows[i][2], *expected);
            assert_eq!(
                serde_json::from_str::<Value>(&rows[i][3]).unwrap(),
                json!([expected])
            );
        }
    }

    #[test]
    fn global_flag_controls_preview_and_csv_across_chunks() {
        let _slot = SCAN_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("input.txt");
        let dst = dir.path().join("output.csv");
        let path = src.to_str().unwrap();
        let out = dst.to_str().unwrap();
        let (tx, rx) = mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |event, v| {
            tx.send((event.to_owned(), v)).unwrap();
        });
        ctx.allow_write(&dst);
        let edge = (4 << 20) - 1;
        for (content, pattern, first, second) in [
            ("a a".to_owned(), "a", 0, 2),
            ("x".repeat(edge) + "ab ab", "ab", edge, edge + 3),
            ("a".to_owned() + &"x".repeat(edge) + "a", "a", 0, edge + 1),
        ] {
            fs::write(&src, content).unwrap();
            ctx.allow_read(&src);
            for (flags, expected) in [("", vec![first]), ("gm", vec![first, second])] {
                start_scan(&ctx, path, pattern, flags, None).unwrap();
                let result = done(&rx, "regex-file");
                let message = export(&ctx, path, pattern, flags, out).unwrap();
                let rows = csv::Reader::from_path(&dst)
                    .unwrap()
                    .records()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
                assert_eq!(
                    (result["matchCount"].as_u64().unwrap() as usize, rows.len()),
                    (expected.len(), expected.len())
                );
                assert_eq!(result["truncated"], false);
                assert_eq!(result["matches"].as_array().unwrap().len(), expected.len());
                assert_eq!(message, format!("已导出 {} 条匹配到 {out}", expected.len()));
                for (i, offset) in expected.iter().enumerate() {
                    assert_eq!(result["matches"][i]["index"], *offset);
                    assert_eq!(rows[i][0], offset.to_string());
                }
            }
        }
    }

    #[test]
    fn preview_and_export_preserve_long_cross_block_match() {
        let _slot = SCAN_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("long.txt");
        let dst = dir.path().join("long.csv");
        let path = src.to_str().unwrap();
        let out = dst.to_str().unwrap();
        let content = format!("B{}E", "x".repeat(4 << 20));
        fs::write(&src, &content).unwrap();
        let (tx, rx) = mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |event, v| {
            tx.send((event.to_owned(), v)).unwrap();
        });
        ctx.allow_read(&src);
        ctx.allow_write(&dst);
        start_scan(&ctx, path, "Bx+E", "g", None).unwrap();
        let result = done(&rx, "regex-file");
        assert_eq!(result["matchCount"], 1);
        assert_eq!(result["matches"][0]["index"], 0);
        assert_eq!(result["matches"][0]["length"], content.len());
        assert_eq!(result["matches"][0]["truncated"], true);
        assert_eq!(result["warning"], "");
        export(&ctx, path, "Bx+E", "g", out).unwrap();
        let mut reader = csv::Reader::from_path(&dst).unwrap();
        let mut rows = reader.records();
        let row = rows.next().unwrap().unwrap();
        assert_eq!(&row[2], content);
        assert!(rows.next().is_none());
    }

    #[test]
    fn large_file_reports_overlap_limit_and_counts_the_boundary_once() {
        use std::io::{Seek, SeekFrom, Write};
        let _slot = SCAN_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("boundary.txt");
        let dst = dir.path().join("boundary.csv");
        let path = src.to_str().unwrap();
        let out = dst.to_str().unwrap();
        let edge = (64u64 << 20) - 1;
        let mut f = File::create(&src).unwrap();
        f.seek(SeekFrom::Start(edge)).unwrap();
        f.write_all(b"AB AB").unwrap();
        drop(f);
        let (tx, rx) = mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |event, v| {
            tx.send((event.to_owned(), v)).unwrap();
        });
        ctx.allow_read(&src);
        ctx.allow_write(&dst);
        assert!(scan::warning(edge + 1).is_empty());
        for (flags, expected) in [("g", 2), ("", 1)] {
            start_scan(&ctx, path, "AB", flags, None).unwrap();
            let result = done(&rx, "regex-file");
            let warning = result["warning"].as_str().unwrap();
            assert!(warning.contains("32 MiB"));
            assert_eq!(result["matchCount"], expected);
            assert_eq!(result["matches"][0]["index"], edge);
            let message = export(&ctx, path, "AB", flags, out).unwrap();
            assert!(message.as_str().unwrap().contains(warning));
            let rows = csv::Reader::from_path(&dst)
                .unwrap()
                .records()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            assert_eq!(rows.len(), expected);
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(row[0], (edge + i as u64 * 3).to_string());
                assert_eq!(&row[2], "AB");
            }
        }
    }

    #[test]
    fn scan_counts_beyond_preview_and_exports_all_rows() {
        let _slot = SCAN_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("sample.log");
        let dst = dir.path().join("data.csv");
        let content =
            "alpha=one\nbeta=two\nalpha=three\n".to_owned() + &"Alpha=more\n".repeat(1005);
        fs::write(&src, &content).unwrap();
        fs::write(&dst, "original").unwrap();
        let path = src.to_str().unwrap();
        let out = dst.to_str().unwrap();
        let (tx, rx) = mpsc::channel();
        let ctx = Context::new(dir.path().to_owned()).with_emitter(move |event, v| {
            tx.send((event.to_owned(), v)).unwrap();
        });
        let pattern = r"alpha=(\w+)";
        assert!(start_scan(&ctx, path, pattern, "gi", None).is_err());
        ctx.allow_read(&src);
        crate::dispatch(
            "StartRegexFileScan",
            &[json!(path), json!(pattern), json!("gi")],
            &ctx,
        )
        .unwrap();
        let result = done(&rx, "regex-file");
        assert_eq!(result["matchCount"], 1007);
        assert_eq!(result["truncated"], true);
        assert_eq!(result["matches"].as_array().unwrap().len(), 1000);
        assert_eq!(result["matches"][0]["match"], "alpha=one");
        assert_eq!(result["matches"][0]["groups"], json!(["one"]));
        assert_eq!(result["matches"][1]["index"], 19);
        assert!(export(&ctx, path, pattern, "gi", out).is_err());
        ctx.allow_write(&src);
        assert!(export(&ctx, path, pattern, "gi", path).is_err());
        assert_eq!(fs::read_to_string(&src).unwrap(), content);
        ctx.allow_write(&dst);
        assert!(export(&ctx, path, "[", "i", out).is_err());
        assert_eq!(fs::read_to_string(&dst).unwrap(), "original");
        export(&ctx, path, pattern, "gi", out).unwrap();
        let mut reader = csv::Reader::from_path(&dst).unwrap();
        assert_eq!(
            reader.headers().unwrap().iter().collect::<Vec<_>>(),
            ["index", "length", "match", "groups_json"]
        );
        let rows = reader.records().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(rows.len(), 1007);
        assert_eq!(&rows[1][0], "19");
        assert_eq!(&rows.last().unwrap()[3], r#"["more"]"#);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.with_emitter(move |event, v| {
            if event == "regex-file-progress" {
                cancel_scan(Some("scan")).unwrap();
            }
            tx.send((event.to_owned(), v)).unwrap();
        });
        crate::dispatch(
            "StartRegexFileScan",
            &[json!(path), json!(pattern), json!("gi"), json!("scan")],
            &ctx,
        )
        .unwrap();
        let result = done(&rx, "regex-file");
        assert_eq!(result["cancelled"], true);
        assert_eq!(result["jobId"], "scan");
    }
}
