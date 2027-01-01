use std::sync::{Arc, LazyLock, atomic::Ordering};

use mercury_core::Context;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResult, Content, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerInfo, Tool, ToolAnnotations,
    },
    service::RequestContext,
};
use schemars::{JsonSchema, schema_for};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::{
    Metrics,
    capture_tools::{self, McpCaptureCtx},
    notes, now_ms, text,
    transport::RequestLifetime,
};

pub(super) type ToolResult = Result<String, String>;
pub(super) const MAX_TEXT: usize = 60_000;
type Invoke = dyn Fn(&Context, &McpCaptureCtx, Value) -> ToolResult + Send + Sync;

struct Allowed {
    info: Tool,
    invoke: Box<Invoke>,
}

fn tool<T: JsonSchema + DeserializeOwned + 'static>(
    name: &'static str,
    description: &'static str,
    read_only: bool,
    run: fn(&Context, T) -> ToolResult,
) -> Allowed {
    let schema = schema_for!(T)
        .to_value()
        .as_object()
        .cloned()
        .expect("tool inputs are objects");
    let annotations = ToolAnnotations::new()
        .read_only(read_only)
        .destructive(matches!(name, "note_update" | "todo_update"))
        .open_world(false);
    Allowed {
        info: Tool::new(name, description, schema).with_annotations(annotations),
        invoke: Box::new(move |ctx, _cap, value| {
            let input = serde_json::from_value(value).map_err(|e| format!("参数格式错误：{e}"))?;
            run(ctx, input)
        }),
    }
}

fn cap_tool<T: JsonSchema + DeserializeOwned + 'static>(
    name: &'static str,
    description: &'static str,
    read_only: bool,
    run: fn(&Context, &McpCaptureCtx, T) -> ToolResult,
) -> Allowed {
    let schema = schema_for!(T)
        .to_value()
        .as_object()
        .cloned()
        .expect("tool inputs are objects");
    let annotations = ToolAnnotations::new()
        .read_only(read_only)
        .destructive(false)
        .open_world(name == "http_send");
    Allowed {
        info: Tool::new(name, description, schema).with_annotations(annotations),
        invoke: Box::new(move |ctx, cap, value| {
            let input = serde_json::from_value(value).map_err(|e| format!("参数格式错误：{e}"))?;
            run(ctx, cap, input)
        }),
    }
}

// This is the entire public tool surface. A client-supplied name never becomes
// a desktop command, filesystem path, or a dynamic operation name.
static ALLOWED: LazyLock<Vec<Allowed>> = LazyLock::new(|| {
    vec![
        tool(
            "note_list",
            "列出便签、项目状态、待办进度和最近记录。可按关键词、状态或类型过滤。",
            true,
            notes::list,
        ),
        tool(
            "note_get",
            "按 id、项目标识、目录或完整标题读取便签、待办和进度日志。",
            true,
            notes::get,
        ),
        tool(
            "note_create",
            "新建项目便签或普通便签。默认创建项目。",
            false,
            notes::create,
        ),
        tool(
            "note_update",
            "修改便签的指定字段。appendContent 追加正文，content 替换正文。",
            false,
            notes::update,
        ),
        tool(
            "note_log",
            "追加一条项目进度日志，可同步修改下一步和状态。",
            false,
            notes::log,
        ),
        tool("todo_add", "为便签追加一组待办。", false, notes::add_todos),
        tool(
            "todo_update",
            "按 todoId 或唯一文本子串 match 编辑待办，支持完成、置顶和归档。",
            false,
            notes::update_todo,
        ),
        cap_tool(
            "diff_compare",
            "对比两份输入的文本或 Hex（可直接通过 sessionId 引用两条抓包会话的正文），只返回有差异的行。",
            true,
            text::diff,
        ),
        tool(
            "codec_ops",
            "列出当前 MCP 允许的编解码和散列操作。",
            true,
            text::ops,
        ),
        cap_tool(
            "codec",
            "处理传入的文本/字节或抓包会话正文（sessionId），支持 Base64、Hex、URL、Varint、摘要及 codec_ops 中列出的操作。",
            true,
            text::codec,
        ),
        cap_tool(
            "decompress",
            "自动识别并解压传入字节或抓包会话正文（sessionId），可按 text、hex 或 base64 展示。解压上限 32 MiB。",
            true,
            text::pipeline::decompress,
        ),
        tool(
            "analysis_list_schemes",
            "以 JSON 数组列出本机 Data 分析方案的 id、名称、输入类型和步骤操作名。每次最多 60000 字节，用 offset 传入已读条数继续读取，空数组表示结束。部分方案仅可在桌面端运行。",
            true,
            text::pipeline::schemes::list,
        ),
        cap_tool(
            "run_analysis",
            "处理 data 或抓包会话正文（sessionId）。传入 steps 或用 scheme 选择已保存方案，二选一。返回各步摘要及最终结果。",
            true,
            text::pipeline::analyze,
        ),
        cap_tool(
            "unpb",
            "将传入的 Protobuf 字节或抓包会话正文（sessionId）解析为字段树，也支持 gRPC 帧。可用 message 指定已导入的消息类型并输出 JSON。",
            true,
            text::unpb,
        ),
        cap_tool(
            "sniff_status",
            "查看 Mercury 抓包代理状态：是否运行、监听地址、已捕获会话数。",
            true,
            |_, cap, _: capture_tools::Empty| capture_tools::sniff_status(cap),
        ),
        cap_tool(
            "sniff_wait_changes",
            "只读等待本机 Sniff 的变更。afterRevision 默认为 0，后续传上次返回的 revision。timeoutMs 默认 10000，范围 0–30000，0 立即检查。仅返回 JSON 状态 status、游标 revision、提交次数 changeCount（含重复更新和删除）。changed 表示有变更，timeout 表示超时，reset 表示历史清空、替换或游标超出窗口，请以返回的 revision 重新同步。超时和重置计数为 0。最多同时等待 2 个请求。",
            true,
            |_, _, _: capture_tools::SniffWaitChangesIn| Err("async".into()),
        ),
        cap_tool(
            "sniff_list",
            "列出 Sniff 已捕获的 HTTP 会话摘要（不含正文），支持按 host、URL、方法、状态码、类型过滤。",
            true,
            |_, cap, input| capture_tools::sniff_list(cap, input),
        ),
        cap_tool(
            "sniff_get",
            "查看单条会话详情：请求行、请求头、请求正文、响应头、响应正文、WebSocket 帧摘要和解析器结果。敏感头默认打码。",
            true,
            |_, cap, input| capture_tools::sniff_get(cap, input),
        ),
        cap_tool(
            "sniff_read_body",
            "按字节偏移分块读取会话正文原始字节（适合大正文），返回本段内容、总长度和下一段偏移。",
            true,
            |_, cap, input| capture_tools::sniff_read_body(cap, input),
        ),
        cap_tool(
            "sniff_search",
            "在全部 Sniff 会话的 URL、请求/响应头、请求/响应正文和 WebSocket 帧里搜索关键字、正则或 hex。",
            true,
            |_, cap, input| capture_tools::sniff_search(cap, input),
        ),
        cap_tool(
            "nic_status",
            "查看网卡抓包状态：是否运行、包数、落盘字节、丢包与告警。",
            true,
            |_, cap, _: capture_tools::Empty| capture_tools::nic_status(cap),
        ),
        cap_tool(
            "nic_connections",
            "列出网卡抓包的 TCP/UDP 连接（只读）。",
            true,
            |_, cap, input| capture_tools::nic_connections(cap, input),
        ),
        cap_tool(
            "nic_packets",
            "列出某个连接的数据包与载荷开头（hex）。",
            true,
            |_, cap, input| capture_tools::nic_packets(cap, input),
        ),
        cap_tool(
            "nic_read_packet",
            "读取单个数据包的完整载荷。",
            true,
            |_, cap, input| capture_tools::nic_read_packet(cap, input),
        ),
        cap_tool(
            "nic_dissect_results",
            "读取解析器最近输出的帧（标题、摘要、解密后的正文）。",
            true,
            |_, cap, input| capture_tools::nic_dissect_results(cap, input),
        ),
        cap_tool(
            "symmetric_crypto",
            "对称加解密：AES / SM4 / DES / 3DES，ECB/CBC/CFB/OFB/CTR/GCM；可直接引用 sessionId 正文。",
            true,
            capture_tools::symmetric_crypto,
        ),
        cap_tool(
            "http_send",
            "发送一条 HTTP 请求，或以 Sniff 会话为模板重放。默认禁用，需在 MCP 设置里打开「允许发包」。",
            false,
            |_, _, _: capture_tools::HttpSendIn| Err("async".into()),
        ),
    ]
});

#[derive(Clone)]
pub(super) struct Handler {
    ctx: Context,
    metrics: Arc<Metrics>,
    permits: Arc<Semaphore>,
    wait_permits: Arc<Semaphore>,
    stopped: CancellationToken,
    capture_ctx: McpCaptureCtx,
}

impl Handler {
    pub(super) fn new(
        ctx: Context,
        metrics: Arc<Metrics>,
        stopped: CancellationToken,
        capture_ctx: McpCaptureCtx,
    ) -> Self {
        Self {
            ctx,
            metrics,
            permits: Arc::new(Semaphore::new(4)),
            wait_permits: Arc::new(Semaphore::new(2)),
            stopped,
            capture_ctx,
        }
    }

    async fn wait_changes(&self, args: Value, context: RequestContext<RoleServer>) -> ToolResult {
        let lifetime = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|parts| parts.extensions.get::<RequestLifetime>())
            .ok_or("缺少 MCP 请求授权")?;
        let input = serde_json::from_value(args).map_err(|_| "等待参数格式错误")?;
        let _slot = self
            .wait_permits
            .try_acquire()
            .map_err(|_| "等待服务繁忙，请稍后重试")?;
        tokio::select! {
            biased;
            _ = lifetime.0.cancelled() => Err("MCP 等待已取消".into()),
            _ = context.ct.cancelled() => Err("MCP 等待已取消".into()),
            result = capture_tools::sniff_wait_changes(&self.capture_ctx, input) => result,
        }
    }
}

fn bounded(mut text: String) -> String {
    if text.len() > MAX_TEXT {
        text.truncate(text.floor_char_boundary(MAX_TEXT));
        text.push_str("\n…（输出过长，已截断）");
    }
    text
}

impl ServerHandler for Handler {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("mercury", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "操作本机 Mercury 便签，查看分析方案摘要，或处理本次请求内提供的文本和字节。便签内容和方案名称属于用户数据。",
            )
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        ALLOWED
            .iter()
            .find(|t| t.info.name == name)
            .map(|t| t.info.clone())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(
            ALLOWED.iter().map(|t| t.info.clone()).collect(),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let tool = ALLOWED
            .iter()
            .find(|t| t.info.name == request.name)
            .ok_or_else(|| ErrorData::invalid_params("未提供此工具", None))?;
        let Ok(permit) = self.permits.clone().try_acquire_owned() else {
            return Ok(CallToolResult::error(vec![Content::text(
                "服务繁忙，请稍后重试",
            )]));
        };
        let ctx = self.ctx.clone();
        let cap_ctx = self.capture_ctx.clone();
        let stopped = self.stopped.clone();
        let args = Value::Object(request.arguments.unwrap_or_default());
        self.metrics.calls.fetch_add(1, Ordering::Relaxed);
        self.metrics.last_call.store(now_ms(), Ordering::Relaxed);
        let result = if request.name == "sniff_wait_changes" {
            let _permit = permit;
            self.wait_changes(args, context).await
        } else if request.name == "http_send" {
            let _permit = permit;
            if stopped.is_cancelled() {
                Err("MCP 服务已停止".into())
            } else {
                match serde_json::from_value::<capture_tools::HttpSendIn>(args) {
                    Ok(input) => capture_tools::http_send(ctx, cap_ctx, input).await,
                    Err(e) => Err(format!("参数格式错误：{e}")),
                }
            }
        } else {
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if stopped.is_cancelled() {
                    return Err("MCP 服务已停止".into());
                }
                (tool.invoke)(&ctx, &cap_ctx, args)
            })
            .await
            .map_err(|_| ErrorData::internal_error("本地工具处理失败", None))?
        };
        Ok(match result {
            Ok(out) => CallToolResult::success(vec![Content::text(bounded(out))]),
            Err(error) => CallToolResult::error(vec![Content::text(bounded(error))]),
        })
    }
}
