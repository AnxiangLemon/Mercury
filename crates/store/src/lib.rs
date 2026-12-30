//! Local Mercury workspace files and line comparison. No desktop runtime is required.
mod config;
mod diff;
mod notes;
mod schemes;
mod workspace;

use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::{fmt, fs, marker::PhantomData, ops::Deref};

use mercury_core::Context;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use serde_json::Value;

pub use notes::apply_notes;
pub use schemes::set_codec_ops;

pub const METHODS: &[&str] = &[
    "LoadPreferences",
    "SavePreferences",
    "LoadRequestCollection",
    "SaveRequestCollection",
    "LoadDiffSessions",
    "SaveDiffSessions",
    "LoadPbTrees",
    "SavePbTrees",
    "LoadAnalysisSchemes",
    "SaveAnalysisSchemes",
    "GetAppConfig",
    "AddOrUpdateConfig",
    "UpdateConfig",
    "DeleteConfig",
    "RenameCategory",
    "GetDataTabLabels",
    "RenameDataTab",
    "ReadText",
    "SaveText",
    "DiffPlain",
    "NotesSnapshot",
    "NotesApply",
];

type StoreResult<T> = Result<T, String>;

fn arg(args: &[Value], index: usize) -> StoreResult<&str> {
    args.get(index)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("第 {} 个参数必须是字符串", index + 1))
}

fn lock(mutex: &Mutex<()>) -> MutexGuard<'_, ()> {
    // Only disk state survives an interrupted edit. No shared in-memory draft to recover.
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn nullable<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

// A derived Rust struct also accepts a positional array. The renderer only
// understands named JSON objects and would silently skip those array entries.
struct Object<T>(T);

impl<T> Deref for Object<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Named<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Named<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON 对象")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        deserializer.deserialize_map(Named(PhantomData))
    }
}

fn strip_json_bom(raw: &mut String) {
    if raw.starts_with('\u{feff}') {
        raw.remove(0);
    }
}

fn read_optional(path: &Path) -> StoreResult<Option<String>> {
    if path.is_symlink() {
        return Err(format!("数据文件不能是符号链接：{}", path.display()));
    }
    match fs::read_to_string(path) {
        Ok(mut data) => {
            if path.extension().is_some_and(|ext| ext == "json") {
                strip_json_bom(&mut data);
            }
            Ok(Some(data))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(format!("读取 {} 失败：{err}", path.display())),
    }
}

pub fn dispatch(method: &str, args: &[Value], ctx: &Context) -> StoreResult<Value> {
    match method {
        "DiffPlain" => diff::compare(arg(args, 0)?, arg(args, 1)?),
        "NotesSnapshot" => notes::snapshot(ctx).map(Value::String),
        "NotesApply" => apply_notes(ctx, arg(args, 0)?, "ui").map(Value::from),
        "LoadAnalysisSchemes" => schemes::load(ctx).map(Value::String),
        "SaveAnalysisSchemes" => schemes::save(ctx, arg(args, 0)?).map(|_| Value::Null),
        "GetAppConfig" | "AddOrUpdateConfig" | "UpdateConfig" | "DeleteConfig"
        | "RenameCategory" => config::apps(method, args, ctx),
        "GetDataTabLabels" | "RenameDataTab" => config::labels(method, args, ctx),
        "ReadText" | "SaveText" => config::text(method, args, ctx),
        _ => workspace::dispatch(method, args, ctx),
    }
}
