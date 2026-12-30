mod ordered;
use base64::{Engine, engine::general_purpose::STANDARD};
use mercury_core::{Context, atomic_write};
use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, SerializeOptions};
use prost_types::{FileDescriptorProto, FileDescriptorSet};
use protox::{
    Compiler,
    file::{ChainFileResolver, File, FileResolver, GoogleFileResolver},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet, VecDeque, btree_map::Entry},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};
use walkdir::WalkDir;

const STORE: &str = "proto_schemas.json";
const MAX_TOTAL: usize = 32 << 20;
const MAX_FILES: usize = 5000;

#[derive(Clone, Deserialize, Serialize)]
struct Source {
    name: String,
    kind: String,
    content: String,
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let file = fs::File::open(path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    if bytes.len() > limit {
        return Err(format!("{} 超出 schema 大小限制", path.display()));
    }
    Ok(bytes)
}

fn read_files(
    paths: impl IntoIterator<Item = PathBuf>,
    root: Option<&Path>,
) -> Result<Vec<Source>, String> {
    let mut sources = Vec::new();
    let mut total = 0;
    let mut names = HashSet::new();
    for path in paths {
        if sources.len() >= MAX_FILES {
            return Err("schema 文件数量超过 5000 个上限".into());
        }
        let name = match root {
            Some(dir) => path.strip_prefix(dir).map_err(|e| e.to_string())?,
            None => Path::new(path.file_name().ok_or("无效 schema 文件名")?),
        };
        let name = name
            .to_str()
            .ok_or("schema 文件名不是 UTF-8")?
            .replace('\\', "/");
        if !names.insert(name.clone()) {
            return Err(format!("文件名重复: {name}，请改用目录导入"));
        }
        let bytes = read_bounded(&path, MAX_TOTAL - total)?;
        let (kind, content) = if is_proto(&path) {
            (
                "proto",
                String::from_utf8(bytes).map_err(|e| format!("{name}: {e}"))?,
            )
        } else {
            ("descriptor", STANDARD.encode(bytes))
        };
        total += content.len();
        if total > MAX_TOTAL {
            return Err("schema 总量超过 32 MiB 上限".into());
        }
        sources.push(Source {
            name,
            kind: kind.into(),
            content,
        });
    }
    Ok(sources)
}

fn is_proto(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("proto"))
}

fn read_directory(root: &Path) -> Result<Vec<Source>, String> {
    let mut paths = Vec::new();
    for entry in WalkDir::new(root).follow_links(false).sort_by_file_name() {
        let entry = entry.map_err(|e| format!("遍历 schema 目录失败: {e}"))?;
        if entry.file_type().is_file() && is_proto(entry.path()) {
            if paths.len() >= MAX_FILES {
                return Err("目录中的 .proto 文件超过 5000 个上限".into());
            }
            paths.push(entry.into_path());
        }
    }
    if paths.is_empty() {
        return Err("目录中没有 .proto 文件".into());
    }
    read_files(paths, Some(root))
}

pub(super) fn import(ctx: &Context, directory: bool) -> Result<Value, String> {
    // Never hold the registry lock while the system dialog is open.
    let dialog = rfd::FileDialog::new().set_title("导入 Protobuf schema");
    let added = if directory {
        let Some(root) = dialog.pick_folder() else {
            return Ok(info(ctx));
        };
        read_directory(&root)?
    } else {
        let Some(paths) = dialog
            .add_filter(
                "Protobuf schema",
                &["proto", "desc", "pb", "protoset", "bin"],
            )
            .add_filter("所有文件", &["*"])
            .pick_files()
        else {
            return Ok(info(ctx));
        };
        read_files(paths, None)?
    };
    add(ctx, added)
}

/// Only explicitly selected files and bundled well-known types can be imported.
/// A schema's import string is never interpreted as a local filesystem path.
struct ImportedFiles(BTreeMap<String, File>);

impl FileResolver for ImportedFiles {
    fn open_file(&self, name: &str) -> Result<File, protox::Error> {
        self.0
            .get(name)
            .cloned()
            .ok_or_else(|| protox::Error::file_not_found(name))
    }
}

fn valid_name(name: &str) -> bool {
    !name.contains(['\\', ':', '\0'])
        && !name.split('/').any(|part| matches!(part, "" | "." | ".."))
}

// Open dependencies before their importers so protox need not recursively walk
// a chain of thousands of native stack frames on a Windows worker thread.
fn compilation_order(files: &BTreeMap<String, File>) -> Result<Vec<String>, String> {
    let mut remaining = BTreeMap::new();
    let mut users = BTreeMap::<&str, Vec<&str>>::new();
    let mut ready = VecDeque::new();
    for (name, file) in files {
        let mut count = 0usize;
        for dependency in &file.file_descriptor_proto().dependency {
            if files.contains_key(dependency) {
                users.entry(dependency).or_default().push(name);
                count += 1;
            }
        }
        if count == 0 {
            ready.push_back(name.as_str());
        }
        remaining.insert(name.as_str(), count);
    }
    let mut names = Vec::with_capacity(files.len());
    while let Some(name) = ready.pop_front() {
        names.push(name.to_owned());
        for user in users.remove(name).unwrap_or_default() {
            if let Some(count) = remaining.get_mut(user) {
                *count -= 1;
                if *count == 0 {
                    ready.push_back(user);
                }
            }
        }
    }
    if let Some((name, _)) = remaining.into_iter().find(|(_, count)| *count > 0) {
        return Err(format!("schema 依赖存在循环，无法编译 {name}"));
    }
    Ok(names)
}

fn compile(sources: &[Source]) -> Result<DescriptorPool, String> {
    if sources.len() > MAX_FILES
        || sources.iter().map(|s| s.content.len()).sum::<usize>() > MAX_TOTAL
    {
        return Err("schema 总量超过 5000 个文件或 32 MiB 上限".into());
    }
    let mut files = BTreeMap::<String, File>::new();
    let mut descriptors = BTreeMap::<String, FileDescriptorProto>::new();
    for source in sources {
        if !valid_name(&source.name) {
            return Err(format!("无效 schema 文件名: {}", source.name));
        }
        if source.kind == "descriptor" {
            let raw = STANDARD
                .decode(&source.content)
                .map_err(|e| format!("{}: {e}", source.name))?;
            let set = FileDescriptorSet::decode(raw.as_slice())
                .map_err(|e| format!("{} 不是有效的 FileDescriptorSet: {e}", source.name))?;
            if set.file.is_empty() {
                return Err(format!("{} 不是有效的 FileDescriptorSet", source.name));
            }
            for mut descriptor in set.file {
                let name = descriptor.name().to_owned();
                if !valid_name(&name) {
                    return Err(format!("无效的 FileDescriptor 文件名: {name}"));
                }
                // Multiple descriptor sets often share the same dependencies.
                // Ignore source coordinates but reject incompatible definitions.
                descriptor.source_code_info = None;
                if let Some(existing) = descriptors.get(&name) {
                    if existing != &descriptor {
                        return Err(format!("存在同名且定义不一致的 schema: {name}"));
                    }
                } else {
                    descriptors.insert(name, descriptor);
                }
            }
        } else {
            let content = source.content.trim_start_matches('\u{feff}');
            let file = File::from_source(&source.name, content)
                .map_err(|e| format!("解析 {} 失败: {e}", source.name))?;
            if files.insert(source.name.clone(), file).is_some() {
                return Err(format!("重复的 schema: {}", source.name));
            }
        }
        if files.len() > MAX_FILES || descriptors.len() > MAX_FILES {
            return Err("schema 展开超过 5000 个文件上限".into());
        }
    }

    // A multiple-file picker yields only basenames. Resolve an unambiguous
    // suffix against actual parsed imports, excluding comments and strings.
    let source_imports: BTreeSet<String> = files
        .values()
        .flat_map(|f| f.file_descriptor_proto().dependency.iter().cloned())
        .collect();
    let imports: BTreeSet<String> = descriptors
        .values()
        .flat_map(|f| f.dependency.iter().cloned())
        .chain(source_imports.iter().cloned())
        .collect();
    let google = GoogleFileResolver::new();
    let mut omitted = Vec::new();
    for wanted in imports {
        if files.contains_key(&wanted) || !valid_name(&wanted) {
            continue;
        }
        let mut candidates = files
            .iter()
            .filter(|(name, f)| {
                f.source().is_some()
                    && (wanted
                        .strip_suffix(name.as_str())
                        .is_some_and(|s| s.ends_with('/'))
                        || name.strip_suffix(&wanted).is_some_and(|s| s.ends_with('/')))
            })
            .map(|(name, _)| name.clone());
        if let Some(one) = candidates.next()
            && candidates.next().is_none()
            && let Some(file) = files.remove(&one)
        {
            let mut descriptor = file.file_descriptor_proto().clone();
            descriptor.name = Some(wanted.clone());
            files.insert(wanted, File::from_file_descriptor_proto(descriptor));
        } else if !source_imports.contains(&wanted)
            && !descriptors.contains_key(&wanted)
            && google.open_file(&wanted).is_err()
        {
            omitted.push(wanted);
        }
    }

    // A descriptor set and source tree can both include the same dependency.
    // Compare after compiling the source, when its type names have been resolved.
    let mut duplicates = Vec::new();
    for (name, descriptor) in descriptors {
        match files.entry(name) {
            Entry::Occupied(entry) => duplicates.push((entry.key().clone(), descriptor)),
            Entry::Vacant(entry) => {
                entry.insert(File::from_file_descriptor_proto(descriptor));
            }
        }
    }
    // Descriptor sets often omit imported annotation files. An empty dependency
    // supplies no symbols, so unresolved field types still fail compilation.
    // A source import always requires a genuinely selected or well-known file.
    if files.len() + omitted.len() > MAX_FILES {
        return Err("schema 展开超过 5000 个文件上限".into());
    }
    for name in omitted {
        let file = FileDescriptorProto {
            name: Some(name.clone()),
            ..Default::default()
        };
        files.insert(name, File::from_file_descriptor_proto(file));
    }

    let names = compilation_order(&files)?;
    let mut resolver = ChainFileResolver::new();
    resolver.add(ImportedFiles(files));
    resolver.add(google);
    let mut compiler = Compiler::with_file_resolver(resolver);
    compiler
        .open_files(&names)
        .map_err(|e| format!("编译 schema 失败: {e}"))?;
    let pool = compiler.descriptor_pool();
    for (name, expected) in duplicates {
        let file = pool
            .get_file_by_name(&name)
            .ok_or_else(|| format!("未编译 {name}"))?;
        let mut actual = file.file_descriptor_proto().clone();
        actual.source_code_info = None;
        if actual != expected {
            return Err(format!("存在同名且定义不一致的 schema: {name}"));
        }
    }
    Ok(pool)
}

struct Registry {
    path: PathBuf,
    stamp: Option<(u64, SystemTime)>,
    sources: Vec<Source>,
    pool: Result<DescriptorPool, String>,
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

impl Registry {
    fn load(path: PathBuf) -> Result<Self, String> {
        let stamp = stamp(&path);
        let sources = if path.try_exists().map_err(|e| e.to_string())? {
            // Escaping control characters in old JSON stores may inflate text.
            let raw = read_bounded(&path, MAX_TOTAL * 6 + (1 << 20))?;
            serde_json::from_slice::<Option<Vec<Source>>>(&raw)
                .map_err(|e| format!("读取 {STORE} 失败: {e}"))?
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let pool = compile(&sources);
        Ok(Self {
            path,
            stamp,
            sources,
            pool,
        })
    }

    fn replace(&mut self, next: Vec<Source>) -> Result<Value, String> {
        // Compile and durably save first. Failed imports/deletions preserve the
        // valid schema pool in memory and the previous file on disk.
        let pool = compile(&next)?;
        let bytes = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
        atomic_write(&self.path, &bytes)?;
        self.stamp = stamp(&self.path);
        self.sources = next;
        self.pool = Ok(pool);
        Ok(self.info())
    }

    fn info(&self) -> Value {
        let files = self.sources.iter().map(|s| &s.name).collect::<Vec<_>>();
        let pool = match &self.pool {
            Err(e) => return json!({"files": files, "messages": [], "methods": [], "error": e}),
            Ok(pool) => pool,
        };
        let mut messages = pool
            .all_messages()
            .filter(|m| !m.is_map_entry() && !m.package_name().starts_with("google.protobuf"))
            .map(|m| m.full_name().to_owned())
            .collect::<Vec<_>>();
        messages.sort_unstable();
        let mut methods = BTreeMap::new();
        for service in pool
            .services()
            .filter(|s| !s.package_name().starts_with("google.protobuf"))
        {
            for method in service.methods() {
                let path = format!("/{}/{}", service.full_name(), method.name());
                let value = json!({
                    "path": path, "input": method.input().full_name(),
                    "output": method.output().full_name(),
                    "clientStream": method.is_client_streaming(),
                    "serverStream": method.is_server_streaming(),
                });
                methods.insert(path, value);
            }
        }
        json!({"files": files, "messages": messages, "methods": methods.into_values().collect::<Vec<_>>()})
    }
}

// One desktop data directory is active at a time. Cloning DescriptorPool only
// increments an Arc, so client calls never retain this lock during network I/O.
static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);

fn with_registry<T>(
    ctx: &Context,
    f: impl FnOnce(&mut Registry) -> Result<T, String>,
) -> Result<T, String> {
    let path = ctx.data_dir.join(STORE);
    let mut cache = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    if cache
        .as_ref()
        .is_none_or(|r| r.path != path || r.stamp != stamp(&path))
    {
        *cache = Some(Registry::load(path)?);
    }
    f(cache.as_mut().expect("registry was initialized"))
}

pub(super) fn info(ctx: &Context) -> Value {
    with_registry(ctx, |r| Ok(r.info()))
        .unwrap_or_else(|e| json!({"files": [], "messages": [], "methods": [], "error": e}))
}

fn add(ctx: &Context, added: Vec<Source>) -> Result<Value, String> {
    with_registry(ctx, |registry| {
        let mut next = registry.sources.clone();
        for file in added {
            if let Some(existing) = next.iter_mut().find(|s| s.name == file.name) {
                *existing = file;
            } else {
                next.push(file);
            }
        }
        registry.replace(next)
    })
}

pub(super) fn remove(ctx: &Context, name: &str) -> Result<Value, String> {
    with_registry(ctx, |registry| {
        let next = registry
            .sources
            .iter()
            .filter(|s| !name.is_empty() && s.name != name)
            .cloned()
            .collect();
        registry.replace(next)
    })
}

pub fn descriptor_pool(ctx: &Context) -> Result<DescriptorPool, String> {
    with_registry(ctx, |registry| registry.pool.clone())
}

fn message(pool: &DescriptorPool, name: &str) -> Result<MessageDescriptor, String> {
    pool.get_message_by_name(name.trim_start_matches('.'))
        .ok_or_else(|| format!("schema 中没有消息类型 {name}"))
}

// Run only after DynamicMessage has validated the wire types and recursion depth.
// Use original slices: re-encoding a padded varint understates the number of
// discarded bytes. A map's entry and value are nested messages too.
fn unknown_bytes(schema: &MessageDescriptor, data: &mut &[u8]) -> Result<usize, String> {
    use prost::encoding::{DecodeContext, WireType, decode_key, skip_field};
    use prost_reflect::Kind;
    let mut size = 0;
    while !data.is_empty() {
        let before = data.len();
        let (number, wire) = decode_key(data).map_err(|e| e.to_string())?;
        if wire == WireType::EndGroup {
            break;
        }
        let kind = schema
            .get_field(number)
            .map(|field| field.kind())
            .or_else(|| schema.get_extension(number).map(|field| field.kind()));
        match (kind, wire) {
            (Some(Kind::Message(child)), WireType::LengthDelimited) => {
                let len = prost::decode_length_delimiter(&mut *data).map_err(|e| e.to_string())?;
                let (mut payload, rest) =
                    data.split_at_checked(len).ok_or("嵌套 Protobuf 长度无效")?;
                size += unknown_bytes(&child, &mut payload)?;
                *data = rest;
            }
            (Some(Kind::Message(child)), WireType::StartGroup) => {
                size += unknown_bytes(&child, data)?;
            }
            (kind, _) => {
                skip_field(wire, number, data, DecodeContext::default())
                    .map_err(|e| e.to_string())?;
                if kind.is_none() {
                    size += before - data.len();
                }
            }
        }
    }
    Ok(size)
}

pub fn decode_json(
    pool: &DescriptorPool,
    name: &str,
    data: &[u8],
) -> Result<(String, usize), String> {
    if data.len() > crate::MAX_BYTES {
        return Err("Protobuf 输入超过 64 MiB 上限".into());
    }
    let descriptor = message(pool, name)?;
    let value = DynamicMessage::decode(descriptor.clone(), data)
        .map_err(|e| format!("按 {name} 解码失败: {e}"))?;
    let unknown = unknown_bytes(&descriptor, &mut &data[..])?;
    let options = SerializeOptions::new().use_proto_field_name(true);
    if ordered::has_maps(&value) {
        let mut object = value
            .serialize_with_options(serde_json::value::Serializer, &options)
            .map_err(|e| format!("序列化 {name} 失败: {e}"))?;
        object.sort_all_objects();
        return Ok((
            serde_json::to_string_pretty(&object).map_err(|e| e.to_string())?,
            unknown,
        ));
    }
    let mut output = Vec::new();
    let mut serializer = serde_json::Serializer::pretty(&mut output);
    value
        .serialize_with_options(&mut serializer, &options)
        .map_err(|e| format!("序列化 {name} 失败: {e}"))?;
    Ok((
        String::from_utf8(output).map_err(|e| e.to_string())?,
        unknown,
    ))
}

pub fn encode_json(pool: &DescriptorPool, name: &str, text: &str) -> Result<Vec<u8>, String> {
    if text.len() > crate::MAX_BYTES {
        return Err("Protobuf JSON 输入超过 64 MiB 上限".into());
    }
    let input = if text.trim().is_empty() { "{}" } else { text };
    let mut de = serde_json::Deserializer::from_str(input);
    let value = DynamicMessage::deserialize(message(pool, name)?, &mut de)
        .map_err(|e| format!("JSON 与 {name} 不匹配: {e}"))?;
    de.end()
        .map_err(|e| format!("JSON 与 {name} 不匹配: {e}"))?;
    if value.encoded_len() > crate::MAX_BYTES {
        return Err("Protobuf 编码超过 64 MiB 上限".into());
    }
    Ok(ordered::encode(value))
}

#[cfg(test)]
mod tests;
