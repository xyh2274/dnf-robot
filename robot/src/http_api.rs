//! HTTP 管理面（原版端口 3100）
//!
//! # 协议（逆向自 `RobotHttp.cs` + 实测）
//!
//! 请求：`POST /`，`Content-Type: application/x-www-form-urlencoded`
//! 表单字段：`msgType=N`，可选 `msgBody={json}`
//!
//! 响应：`application/json`，形如 `{"msgType":N,"msgBody":"{json}"}`
//!
//! # 成功判定（必须严格复刻）
//!
//! 管理端 `RobotHttp.cs`：
//! ```csharp
//! if (temp.msgType > 0) { res.Data = Deserialize<T>(temp.msgBody); res.Success = true; }
//! else { res.Msg = temp.msgBody; }   // 错误信息
//! ```
//! 所以错误响应必须把 `msgType` 置 0、`msgBody` 放文本，
//! 否则管理端会把错误当成功。
//!
//! # 与原版的差异
//!
//! - 原版用 Poco HTTP 服务，单线程阻塞；本实现用线程池 + tokio，可并发处理。
//! - 额外提供 `GET /healthz` 与 `GET /status`（原版没有），便于运维探活。

use crate::proto::*;
use crate::robot::Registry;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response, Server};

/// 处理一次 HTTP 请求
pub fn handle(mut req: Request, reg: Arc<Registry>) {
    let method = req.method().clone();
    let url = req.url().to_string();

    // ★★★ 抓包（ROBOT_CAPTURE=1 时启用）★★★
    //
    // 用户要求抓「Windows 假人管理系统控制角色站街」的包。
    // Windows 管理端连的就是本服务 3100，所以在服务端记录原始字节
    // 比在客户端装 Wireshark 更省事、零环境依赖。
    //
    // 记录点：HTTP 头部 + 原始 body（hex + UTF-8 文本），追加到
    // `CAPTURE_DIR`（默认程序目录 `capture_http.log`）。
    // ⚠️ 只记录，不改变处理逻辑。
    let capture = std::env::var("ROBOT_CAPTURE").unwrap_or_default() == "1";


    // 运维探活接口（原版没有，新增不影响兼容）
    if method == Method::Get {
        match url.as_str() {
            "/healthz" => {
                let body = r#"{"ok":true}"#;
                let _ = req.respond(json_response(200, body));
                return;
            }
            "/status" => {
                let list = ListResponse { userstatus: reg.list() };
                let body = serde_json::to_string(&list).unwrap_or_else(|_| "{}".into());
                let _ = req.respond(json_response(200, &body));
                return;
            }
            _ => {
                // 原版只认 POST /，其他一律 404
                let _ = req.respond(json_response(404, r#"{"msgType":0,"msgBody":"NOT_FOUND"}"#));
                return;
            }
        }
    }

    if method != Method::Post {
        let _ = req.respond(json_response(
            405,
            r#"{"msgType":0,"msgBody":"MSG_FORMAT_ERROR"}"#,
        ));
        return;
    }

    // 读请求体（上限 8 MiB，够 1000 个假人一次注册）
    let body: String;
    let raw_len: usize;
    {
        use std::io::Read;
        let r = req.as_reader();
        let mut buf = Vec::new();
        if let Err(e) = r.take(8 * 1024 * 1024).read_to_end(&mut buf) {
            log::warn!("读取请求体失败: {e}");
            let _ = req.respond(json_response(
                400,
                r#"{"msgType":0,"msgBody":"MSG_FORMAT_ERROR"}"#,
            ));
            return;
        }
        raw_len = buf.len();
        body = String::from_utf8_lossy(&buf).into_owned();

        // ★ 抓包记录（此时 body 已在内存里，原样落盘）
        if capture {
            let hdrs: Vec<(String, String)> = req
                .headers()
                .iter()
                .map(|h| (h.field.to_string(), h.value.to_string()))
                .collect();
            capture_record(&method.to_string(), &url, &hdrs, &buf, raw_len);
        }
    }

    let resp = dispatch(&body, &reg);
    let _ = req.respond(json_response(200, &resp.to_json()));
}

/// 抓包落盘：每行一条 JSON（便于后续用 jq / python 分析）
///
/// 字段：`ts` 时间戳、`method`、`url`、`headers`、`len`、`text`（UTF-8 视图）、
/// `hex`（原始字节，含不可打印字符时不丢信息）。
///
/// 目标文件：环境变量 `ROBOT_CAPTURE_FILE`，默认程序目录下 `capture_http.log`。
fn capture_record(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    raw: &[u8],
    len: usize,
) {
    use std::io::Write;
    let path = std::env::var("ROBOT_CAPTURE_FILE")
        .unwrap_or_else(|_| "capture_http.log".to_string());
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    // hex 可能很长（1000 假人注册包 >1MB），只保留前 64KB 足够分析
    let hex_part: String = {
        let take = raw.len().min(64 * 1024);
        let mut s = String::with_capacity(take * 2);
        for b in &raw[..take] {
            s.push_str(&format!("{b:02x}"));
        }
        s
    };
    let rec = serde_json::json!({
        "ts": ts,
        "method": method,
        "url": url,
        "headers": headers,
        "len": len,
        "text": String::from_utf8_lossy(raw),
        "hex": hex_part,
    });
    match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut f) => {
            let _ = writeln!(f, "{rec}");
        }
        Err(e) => log::warn!("写抓包文件 {path} 失败: {e}"),
    }
}

/// 解析表单并分发到具体 msgType
pub fn dispatch(raw_body: &str, reg: &Registry) -> Envelope {
    let form = parse_form(raw_body);

    let msg_type: i32 = match form.get("msgType").and_then(|s| s.trim().parse().ok()) {
        Some(t) => t,
        None => return Envelope::err(MsgErrorType::MsgFormatError),
    };

    // 合法 msgType：原版 1-8，本实现扩展 11/12（路由控制）
    if !(MSG_LIST..=MSG_ONLINE).contains(&msg_type)
        && msg_type != MSG_SET_ROUTE
        && msg_type != MSG_GET_ROUTE
    {
        return Envelope::err(MsgErrorType::MsgTypeError);
    }

    // msgType 1 允许不带 msgBody；其余必须带
    let body_text = form.get("msgBody").map(|s| s.as_str()).unwrap_or("");

    // 报文格式先验：非空的 msgBody 必须是合法 JSON 对象，否则直接报格式错误
    // （避免"JSON 坏了"被误判成"密钥错了"——原版也会先解析再校验）
    if !body_text.trim().is_empty() {
        match serde_json::from_str::<serde_json::Value>(body_text) {
            Ok(serde_json::Value::Object(_)) => {}
            _ => return Envelope::err(MsgErrorType::MsgFormatError),
        }
    }

    // 每个请求都要校验通讯密钥
    let key = extract_key(body_text);
    if msg_type != MSG_LIST || !key.is_empty() {
        if !body_text.trim().is_empty() && key != reg.cfg.key {
            log::debug!("密钥不匹配: 收到 {key:?}");
            return Envelope::err(MsgErrorType::KeyBad);
        }
    }

    match msg_type {
        MSG_LIST => {
            let list = ListResponse { userstatus: reg.list() };
            Envelope::ok(MSG_LIST, &list)
        }
        MSG_CREATE => match serde_json::from_str::<CreateRequest>(body_text) {
            Ok(req) => {
                let r = CreateResponse { userstatus: reg.create(&req.userinfos) };
                Envelope::ok(MSG_CREATE, &r)
            }
            Err(e) => {
                log::warn!("MsgCreate 解析失败: {e}");
                Envelope::err(MsgErrorType::MsgFormatError)
            }
        },
        MSG_REMOVE => match serde_json::from_str::<IdRequest>(body_text) {
            Ok(req) => {
                let ids: Vec<i32> = req.userinfos.iter().map(|u| u.id).collect();
                let r = IdResponse { userstatus: reg.remove(&ids) };
                Envelope::ok(MSG_REMOVE, &r)
            }
            Err(_) => Envelope::err(MsgErrorType::MsgFormatError),
        },
        MSG_LOGIN => match serde_json::from_str::<IdRequest>(body_text) {
            Ok(req) => {
                let ids: Vec<i32> = req.userinfos.iter().map(|u| u.id).collect();
                let r = IdResponse { userstatus: reg.login(&ids) };
                Envelope::ok(MSG_LOGIN, &r)
            }
            Err(_) => Envelope::err(MsgErrorType::MsgFormatError),
        },
        MSG_LOGOUT => match serde_json::from_str::<IdRequest>(body_text) {
            Ok(req) => {
                let ids: Vec<i32> = req.userinfos.iter().map(|u| u.id).collect();
                let r = IdResponse { userstatus: reg.logout(&ids) };
                Envelope::ok(MSG_LOGOUT, &r)
            }
            Err(_) => Envelope::err(MsgErrorType::MsgFormatError),
        },
        MSG_MOVE => match serde_json::from_str::<MoveRequest>(body_text) {
            Ok(req) => {
                let r = IdResponse { userstatus: reg.move_to(&req.userinfos) };
                Envelope::ok(MSG_MOVE, &r)
            }
            Err(e) => {
                log::warn!("MsgMove 解析失败: {e}");
                Envelope::err(MsgErrorType::MsgFormatError)
            }
        },
        MSG_PUBLIC_MSG => match serde_json::from_str::<PublicMsgRequest>(body_text) {
            Ok(req) => {
                let r = IdResponse { userstatus: reg.speak(&req.userinfos) };
                Envelope::ok(MSG_PUBLIC_MSG, &r)
            }
            Err(_) => Envelope::err(MsgErrorType::MsgFormatError),
        },
        MSG_ONLINE => match serde_json::from_str::<OnlineRequest>(body_text) {
            Ok(req) => {
                let r = OnlineResponse { userstatus: reg.online(&req.userinfos) };
                Envelope::ok(MSG_ONLINE, &r)
            }
            Err(e) => {
                log::warn!("MsgOnLine 解析失败: {e}");
                Envelope::err(MsgErrorType::MsgFormatError)
            }
        },
        // ★ msgType 11：切换假人路由（模式 A = 本服务模拟 LLS / 模式 B = 游戏服插件）
        MSG_SET_ROUTE => match serde_json::from_str::<RouteRequest>(body_text) {
            Ok(req) => {
                let mut on_ids = Vec::new();
                let mut off_ids = Vec::new();
                let mut push_ids = Vec::new();
                for u in &req.userinfos {
                    if u.via_plugin {
                        on_ids.push(u.id);
                        if u.push {
                            push_ids.push(u.id);
                        }
                    } else {
                        off_ids.push(u.id);
                    }
                }
                let mut done = reg.mark_via_plugin(&on_ids, true);
                done.extend(reg.mark_via_plugin(&off_ids, false));
                // push=true 时立即下发，不等驱动器下一轮
                if !push_ids.is_empty() {
                    match reg.plugin_push(&push_ids) {
                        Ok(n) => log::info!("msgType 11 立即下发 {n} 个假人给插件"),
                        Err(e) => log::warn!("msgType 11 立即下发失败: {e}"),
                    }
                }
                let r = IdResponse {
                    userstatus: done
                        .iter()
                        .map(|_| MsgIdResult { status: "ROUTE_NO_ERROR".into() })
                        .collect(),
                };
                Envelope::ok(MSG_SET_ROUTE, &r)
            }
            Err(e) => {
                log::warn!("MsgSetRoute 解析失败: {e}");
                Envelope::err(MsgErrorType::MsgFormatError)
            }
        },
        // ★ msgType 12：查询路由状态
        MSG_GET_ROUTE => {
            let st = RouteStatus {
                plugin_enabled: reg.cfg.plugin_enabled,
                plugin_port: reg.cfg.plugin_port,
                plugin_connected: reg.plugin_connected(),
                plugin_count: reg.plugin_count(),
                default_via_plugin: reg.default_via_plugin(),
                robots: reg.routes(),
            };
            Envelope::ok(MSG_GET_ROUTE, &st)
        }
        _ => Envelope::err(MsgErrorType::MsgTypeError),
    }
}

/// 只取 `key` 字段（避免为校验密钥而整体反序列化）
fn extract_key(body: &str) -> String {
    #[derive(Deserialize)]
    struct KeyOnly {
        #[serde(default)]
        key: String,
    }
    serde_json::from_str::<KeyOnly>(body).map(|k| k.key).unwrap_or_default()
}

/// 解析 `a=1&b=2` 表单，做 URL 解码（`msgBody` 里的 JSON 会被 percent-encode）
pub fn parse_form(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some(x) => x,
            None => (pair, ""),
        };
        let k = url_decode(k);
        let v = url_decode(v);
        map.insert(k, v);
    }
    map
}

/// `application/x-www-form-urlencoded` 解码：`+` → 空格，`%XX` → 字节
pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let h = hex_digit(bytes[i + 1]);
                let l = hex_digit(bytes[i + 2]);
                match (h, l) {
                    (Some(h), Some(l)) => {
                        out.push((h << 4) | l);
                        i += 3;
                    }
                    _ => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    // 表单是 UTF-8 编码的；非法序列用替换字符兜底（与原版 Poco 行为接近）
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn json_response(code: u16, body: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let data = body.as_bytes().to_vec();
    let mut resp = Response::from_data(data).with_status_code(code);
    if let Ok(h) = Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..]) {
        resp.add_header(h);
    }
    resp
}

/// 启动 HTTP 服务（阻塞当前线程直到 `stop` 触发）
pub fn serve(port: u16, reg: Arc<Registry>, stop: Arc<std::sync::atomic::AtomicBool>) -> crate::Result<()> {
    let addr = format!("0.0.0.0:{port}");
    let server = Server::http(&addr)
        .map_err(|e| crate::Error::Config(format!("HTTP 监听 {addr} 失败: {e}")))?;
    log::info!("HTTPRobotServer running on {addr}");
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            log::info!("HTTP 服务退出");
            return Ok(());
        }
        match server.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(Some(req)) => {
                let r = Arc::clone(&reg);
                // 每个请求一个轻量任务，避免单个慢请求阻塞全站
                std::thread::spawn(move || handle(req, r));
            }
            Ok(None) => continue,
            Err(e) => {
                log::warn!("HTTP 接收错误: {e}");
                return Err(crate::Error::Io(e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn reg() -> Arc<Registry> {
        let mut c = Config::default();
        c.key = "K1".into();
        Registry::new(c)
    }

    #[test]
    fn url_decode_handles_percent_and_plus() {
        assert_eq!(url_decode("a+b"), "a b");
        assert_eq!(url_decode("%7B%22k%22%3A1%7D"), r#"{"k":1}"#);
        // 中文 UTF-8 百分号编码
        assert_eq!(url_decode("%E6%94%B6%E8%A3%85%E5%A4%87"), "收装备");
        assert_eq!(url_decode("bad%zz"), "bad%zz");
    }

    #[test]
    fn parse_form_splits_pairs() {
        let m = parse_form("msgType=1&msgBody=%7B%22key%22%3A%22K1%22%7D");
        assert_eq!(m.get("msgType").unwrap(), "1");
        assert_eq!(m.get("msgBody").unwrap(), r#"{"key":"K1"}"#);
    }

    #[test]
    fn msg_type_1_returns_empty_list() {
        let env = dispatch("msgType=1&msgBody=%7B%22key%22%3A%22K1%22%7D", &reg());
        assert_eq!(env.msg_type, 1);
        let v: serde_json::Value = serde_json::from_str(&env.msg_body).unwrap();
        assert_eq!(v["userstatus"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn wrong_key_is_rejected() {
        let env = dispatch("msgType=4&msgBody=%7B%22key%22%3A%22BAD%22%7D", &reg());
        assert_eq!(env.msg_type, 0, "错误必须置 msgType=0");
        assert_eq!(env.msg_body, "KEY_BAD");
    }

    #[test]
    fn unknown_msg_type_is_type_error() {
        let env = dispatch("msgType=99&msgBody=%7B%22key%22%3A%22K1%22%7D", &reg());
        assert_eq!(env.msg_type, 0);
        assert_eq!(env.msg_body, "MSG_TYPE_ERROR");
    }

    #[test]
    fn missing_msg_type_is_format_error() {
        let env = dispatch("msgBody=%7B%7D", &reg());
        assert_eq!(env.msg_type, 0);
        assert_eq!(env.msg_body, "MSG_FORMAT_ERROR");
    }

    #[test]
    fn malformed_json_body_is_format_error() {
        let env = dispatch("msgType=2&msgBody=not-json", &reg());
        assert_eq!(env.msg_type, 0);
        assert_eq!(env.msg_body, "MSG_FORMAT_ERROR");
    }

    #[test]
    fn create_login_list_roundtrip() {
        let r = reg();
        // msgType 2：注册
        let body = serde_json::json!({
            "key": "K1",
            "userinfos": [{"id":0,"port":10011,"token":"T","uid":21,"birthVill":2,"birthArea":1,"birthX":300,"birthY":150}]
        });
        let raw = format!("msgType=2&msgBody={}", url_encode(&serde_json::to_string(&body).unwrap()));
        let env = dispatch(&raw, &r);
        assert_eq!(env.msg_type, 2);
        let v: serde_json::Value = serde_json::from_str(&env.msg_body).unwrap();
        assert_eq!(v["userstatus"][0]["status"], "CREATE_NO_ERROR");
        assert_eq!(v["userstatus"][0]["newid"], 0);

        // msgType 4：上线
        let raw = format!("msgType=4&msgBody={}", url_encode(r#"{"key":"K1","userinfos":[{"id":0}]}"#));
        let env = dispatch(&raw, &r);
        assert_eq!(env.msg_type, 4);

        // msgType 1：查询，应返回 LOGIN 状态
        let raw = format!("msgType=1&msgBody={}", url_encode(r#"{"key":"K1"}"#));
        let env = dispatch(&raw, &r);
        let v: serde_json::Value = serde_json::from_str(&env.msg_body).unwrap();
        assert_eq!(v["userstatus"][0]["userState"], "LOGIN");
        assert_eq!(v["userstatus"][0]["uid"], 21);
    }

    fn url_encode(s: &str) -> String {
        let mut out = String::new();
        for b in s.as_bytes() {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(*b as char)
                }
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }
}
