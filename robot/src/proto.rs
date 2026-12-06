//! protobuf 兼容层（JSON 映射）
//!
//! # 为什么不用真 protobuf
//!
//! 原版 `RobotOnLineServer1.exe` 内部用 protobuf 定义消息，但**对外暴露的 HTTP 接口是
//! JSON**：请求 `msgType=N&msgBody={json}`，响应 `{"msgType":N,"msgBody":"{json}"}`。
//! 管理端 `RobotHttp.cs` 用 `JsonConvert.DeserializeObject<T>(temp.msgBody)` 解析，
//! 说明线上跑的就是 JSON。
//!
//! 因此本实现直接用 serde 定义等价结构，**不引入 protobuf 依赖**，
//! 既减少体积也保证 100% 字段兼容。
//!
//! # 枚举的字符串形态（重要）
//!
//! 原版 protobuf 的枚举在 JSON 里**序列化成名字字符串**（`json_name` 默认行为）：
//! `"userState":"RUN"`、`"lastError":"NONE_ERROR"`，而不是数字 3 / 0。
//! 逆向证据：`tools/robotweb/app.py` 的注释"服务端实际返回的是枚举名字符串，不是数字"，
//! 且 `robot.py::STATE_CN` 用字符串做键。本实现严格跟随字符串形态。

use serde::{Deserialize, Serialize};

/// 请求里的 `msgType` 只能是 1-8
pub const MSG_LIST: i32 = 1;
pub const MSG_CREATE: i32 = 2;
pub const MSG_REMOVE: i32 = 3;
pub const MSG_LOGIN: i32 = 4;
pub const MSG_LOGOUT: i32 = 5;
pub const MSG_MOVE: i32 = 6;
pub const MSG_PUBLIC_MSG: i32 = 7;
pub const MSG_ONLINE: i32 = 8;
/// ★ 本实现新增（原版 1-8 之后扩展，管理端不认识会直接忽略，向后兼容）
///
/// 请求假人走哪条路：模式 A（`client.rs` 模拟 LLS 客户端）
/// 还是模式 B（游戏服 UserOnLine 插件内部创建）。
pub const MSG_SET_ROUTE: i32 = 11;
/// 查询路由状态（哪些假人走插件、插件是否已接入）
pub const MSG_GET_ROUTE: i32 = 12;

/// 通用错误类型（`MsgError.proto`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum MsgErrorType {
    NoError,
    MsgErrorMsg,
    MsgTypeError,
    MsgNotOpen,
    MsgFormatError,
    KeyBad,
}

impl MsgErrorType {
    /// 原版枚举名（不带下划线分隔变体，需手工映射）
    pub fn as_str(self) -> &'static str {
        match self {
            MsgErrorType::NoError => "NO_ERROR",
            MsgErrorType::MsgErrorMsg => "MSG_ERROR_MSG",
            MsgErrorType::MsgTypeError => "MSG_TYPE_ERROR",
            MsgErrorType::MsgNotOpen => "MSG_NOT_OPEN",
            MsgErrorType::MsgFormatError => "MSG_FORMAT_ERROR",
            MsgErrorType::KeyBad => "KEY_BAD",
        }
    }
}

/// 假人运行状态（`MsgListUserState`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RobotState {
    /// 已停止
    Stop,
    /// 初始化
    Init,
    /// 登录中
    Login,
    /// 在线运行
    Run,
    /// 清理中
    Clean,
    /// 异常
    Wrong,
}

impl RobotState {
    pub fn as_str(self) -> &'static str {
        match self {
            RobotState::Stop => "STOP",
            RobotState::Init => "INIT",
            RobotState::Login => "LOGIN",
            RobotState::Run => "RUN",
            RobotState::Clean => "CLEAN",
            RobotState::Wrong => "WRONG",
        }
    }

    /// 原版把枚举名写进 JSON；解析时同时容忍数字（老脚本可能发数字）
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        match v {
            serde_json::Value::String(s) => Self::from_name(s),
            serde_json::Value::Number(n) => match n.as_u64() {
                Some(0) => Some(RobotState::Stop),
                Some(1) => Some(RobotState::Init),
                Some(2) => Some(RobotState::Login),
                Some(3) => Some(RobotState::Run),
                Some(4) => Some(RobotState::Clean),
                Some(5) => Some(RobotState::Wrong),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "STOP" => RobotState::Stop,
            "INIT" => RobotState::Init,
            "LOGIN" => RobotState::Login,
            "RUN" => RobotState::Run,
            "CLEAN" => RobotState::Clean,
            "WRONG" => RobotState::Wrong,
            _ => return None,
        })
    }
}

/// 最后一次错误（`MsgListUserError`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum RobotError {
    NoneError,
    ConnectError,
    StartRecvError,
    CloseError,
    LoginSendError,
    MaxReconnectError,
    NormalDropError,
    BadTokenError,
    BadCidError,
}

impl RobotError {
    pub fn as_str(self) -> &'static str {
        match self {
            RobotError::NoneError => "NONE_ERROR",
            RobotError::ConnectError => "CONNECT_ERROR",
            RobotError::StartRecvError => "START_RECV_ERROR",
            RobotError::CloseError => "CLOSE_ERROR",
            RobotError::LoginSendError => "LOGIN_SEND_ERROR",
            RobotError::MaxReconnectError => "MAX_RECONNECT_ERROR",
            RobotError::NormalDropError => "NORMAL_DROP_ERROR",
            RobotError::BadTokenError => "BAD_TOKEN_ERROR",
            RobotError::BadCidError => "BAD_CID_ERROR",
        }
    }
}

/// msgType 1 的单条结果（`MsgListResult`）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgListResult {
    pub id: i32,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub port: i32,
    #[serde(default)]
    pub uid: i32,
    #[serde(default)]
    pub cid: i32,
    #[serde(rename = "connCount", default)]
    pub conn_count: i32,
    #[serde(rename = "maxReConn", default)]
    pub max_reconn: i32,
    /// 原版返回枚举**名字符串**
    #[serde(rename = "userState", default)]
    pub user_state: String,
    /// 原版返回枚举**名字符串**
    #[serde(rename = "lastError", default)]
    pub last_error: String,
    #[serde(rename = "curVill", default)]
    pub cur_vill: i32,
    #[serde(rename = "curArea", default)]
    pub cur_area: i32,
    #[serde(rename = "curX", default)]
    pub cur_x: i32,
    #[serde(rename = "curY", default)]
    pub cur_y: i32,
    #[serde(rename = "runTime", default)]
    pub run_time: i32,
}

/// msgType 2 的注册项（`MsgCreateUserInfo`）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgCreateUserInfo {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub port: i32,
    #[serde(default)]
    pub delay: i32,
    /// 私钥加密后的登录凭据（Base64）
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub uid: i32,
    #[serde(default)]
    pub cid: i32,
    #[serde(rename = "maxReConn", default)]
    pub max_reconn: i32,
    #[serde(rename = "reDelay", default)]
    pub re_delay: i32,
    #[serde(rename = "birthVill", default)]
    pub birth_vill: i32,
    #[serde(rename = "birthArea", default)]
    pub birth_area: i32,
    #[serde(rename = "birthX", default)]
    pub birth_x: i32,
    #[serde(rename = "birthY", default)]
    pub birth_y: i32,
}

/// msgType 2 的结果（`MsgCreateResult`）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgCreateResult {
    /// `CREATE_NO_ERROR` / `CREATE_MAX_REACHED`
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub newid: i32,
}

/// 只带 id 的请求项（msgType 3/4/5）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgIdUserInfo {
    #[serde(default)]
    pub id: i32,
}

/// ★ msgType 11 的请求项：设置假人走哪条路
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgRouteUserInfo {
    #[serde(default)]
    pub id: i32,
    /// true = 交给游戏服插件创建（模式 B）；false = 本服务模拟 LLS（模式 A）
    #[serde(rename = "viaPlugin", default)]
    pub via_plugin: bool,
    /// 设置后是否立即下发（默认 false，等驱动器下一轮捞）
    #[serde(default)]
    pub push: bool,
}

/// ★ msgType 12 的响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteStatus {
    #[serde(rename = "pluginEnabled")]
    pub plugin_enabled: bool,
    #[serde(rename = "pluginPort")]
    pub plugin_port: u16,
    #[serde(rename = "pluginConnected")]
    pub plugin_connected: bool,
    #[serde(rename = "pluginCount")]
    pub plugin_count: usize,
    #[serde(rename = "defaultViaPlugin")]
    pub default_via_plugin: bool,
    pub robots: Vec<RobotRoute>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RobotRoute {
    pub id: i32,
    #[serde(rename = "viaPlugin")]
    pub via_plugin: bool,
}

/// 通用结果（msgType 3/4/5/6/7）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgIdResult {
    #[serde(default)]
    pub status: String,
}

/// msgType 6 移动项（`MsgMoveUserInfo`）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgMoveUserInfo {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub village: i32,
    #[serde(default)]
    pub area: i32,
    /// 走路类型，正常 5
    #[serde(default)]
    pub r#type: i32,
    /// 速度，正常 100
    #[serde(default)]
    pub speed: i32,
    /// 管理端 `MoveData` 还带目的地坐标；原版 protobuf 未声明，但实测会透传
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
}

/// msgType 7 喊话项（`MsgPublicMsgUserInfo`）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsgPublicMsgUserInfo {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub msg: String,
}

/// 摆摊物品（`MsgOnLineStoreItem`）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MsgOnlineStoreItem {
    #[serde(default)]
    pub index: i32,
    #[serde(rename = "boxType", default)]
    pub box_type: i32,
    #[serde(rename = "boxIndex", default)]
    pub box_index: i32,
    #[serde(default)]
    pub price: i32,
    #[serde(default)]
    pub count: i32,
}

/// msgType 8 上线项（`MsgOnLineUserInfo`）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MsgOnlineUserInfo {
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub port: i32,
    #[serde(default)]
    pub delay: i32,
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub uid: i32,
    #[serde(default)]
    pub cid: i32,
    #[serde(rename = "maxReConn", default)]
    pub max_reconn: i32,
    #[serde(rename = "reDelay", default)]
    pub re_delay: i32,
    #[serde(rename = "birthVill", default)]
    pub birth_vill: i32,
    #[serde(rename = "birthArea", default)]
    pub birth_area: i32,
    #[serde(rename = "birthX", default)]
    pub birth_x: i32,
    #[serde(rename = "birthY", default)]
    pub birth_y: i32,
    /// 分解开关
    #[serde(rename = "disOpen", default)]
    pub dis_open: i32,
    /// 分解费用
    #[serde(rename = "disCost", default)]
    pub dis_cost: i32,
    /// 摆摊开关
    #[serde(rename = "storeOpen", default)]
    pub store_open: i32,
    /// 摊位名
    #[serde(rename = "storeTitle", default)]
    pub store_title: String,
    /// 摊位物品
    #[serde(rename = "storeInfo", default)]
    pub store_info: Vec<MsgOnlineStoreItem>,
}

// ============================================================
// 请求 / 响应信封
// ============================================================

/// 各 msgType 的请求体（都带 `key` 通讯密钥）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRequest {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub userinfos: Vec<MsgCreateUserInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdRequest {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub userinfos: Vec<MsgIdUserInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveRequest {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub userinfos: Vec<MsgMoveUserInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicMsgRequest {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub userinfos: Vec<MsgPublicMsgUserInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnlineRequest {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub userinfos: Vec<MsgOnlineUserInfo>,
}

/// ★ msgType 11 请求：切换假人的路由（模式 A ↔ 模式 B）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteRequest {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub userinfos: Vec<MsgRouteUserInfo>,
}

/// 响应封装：`{"msgType":N,"msgBody":"{...}"}`
///
/// 注意 `msgBody` 是**字符串**（内嵌 JSON），与原版一致。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(rename = "msgType")]
    pub msg_type: i32,
    #[serde(rename = "msgBody")]
    pub msg_body: String,
}

impl Envelope {
    /// 成功响应：msgType 原样回填，msgBody 为序列化后的数据
    pub fn ok<T: Serialize>(msg_type: i32, body: &T) -> Self {
        Envelope {
            msg_type,
            msg_body: serde_json::to_string(body).unwrap_or_else(|_| "{}".into()),
        }
    }

    /// 错误响应：msgType 置 0（原版 `RobotHttp.cs` 判 `temp.msgType > 0` 为成功）
    pub fn err(kind: MsgErrorType) -> Self {
        Envelope {
            msg_type: 0,
            msg_body: kind.as_str().to_string(),
        }
    }

    /// 带文本的错误响应
    pub fn err_text(text: impl Into<String>) -> Self {
        Envelope {
            msg_type: 0,
            msg_body: text.into(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| r#"{"msgType":0,"msgBody":"MSG_FORMAT_ERROR"}"#.into())
    }
}

// ============================================================
// 各 msgType 的响应体
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListResponse {
    #[serde(default)]
    pub userstatus: Vec<MsgListResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateResponse {
    #[serde(default)]
    pub userstatus: Vec<MsgCreateResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdResponse {
    #[serde(default)]
    pub userstatus: Vec<MsgIdResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnlineResponse {
    #[serde(default)]
    pub userstatus: Vec<MsgIdResult>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_ok_has_string_body() {
        let r = ListResponse { userstatus: vec![] };
        let env = Envelope::ok(MSG_LIST, &r);
        assert_eq!(env.msg_type, 1);
        assert_eq!(env.msg_body, "{\"userstatus\":[]}");
    }

    #[test]
    fn envelope_err_zeroes_msg_type() {
        let env = Envelope::err(MsgErrorType::KeyBad);
        assert_eq!(env.msg_type, 0);
        assert_eq!(env.msg_body, "KEY_BAD");
    }

    #[test]
    fn list_result_uses_camel_case_and_enum_names() {
        let r = MsgListResult {
            id: 3,
            ip: "0.0.0.0".into(),
            port: 10011,
            uid: 21,
            cid: 0,
            conn_count: 1,
            max_reconn: 20,
            user_state: RobotState::Run.as_str().into(),
            last_error: RobotError::NoneError.as_str().into(),
            cur_vill: 2,
            cur_area: 1,
            cur_x: 500,
            cur_y: 200,
            run_time: 42,
        };
        let j = serde_json::to_string(&r).unwrap();
        assert!(j.contains("\"userState\":\"RUN\""), "实际: {j}");
        assert!(j.contains("\"lastError\":\"NONE_ERROR\""), "实际: {j}");
        assert!(j.contains("\"curVill\":2"), "实际: {j}");
        assert!(j.contains("\"runTime\":42"), "实际: {j}");
        assert!(j.contains("\"maxReConn\":20"), "实际: {j}");
    }

    #[test]
    fn create_request_parses_manager_payload() {
        // 来自 import_robots.py::build_payload 的真实结构
        let raw = r#"{"key":"5A9B4B","userinfos":[{"id":0,"ip":"0.0.0.0","port":10011,"delay":100,"token":"QUJD","uid":21,"cid":0,"maxReConn":20,"reDelay":5,"birthVill":2,"birthArea":1,"birthX":300,"birthY":150}]}"#;
        let req: CreateRequest = serde_json::from_str(raw).unwrap();
        assert_eq!(req.userinfos.len(), 1);
        assert_eq!(req.userinfos[0].uid, 21);
        assert_eq!(req.userinfos[0].birth_x, 300);
        assert_eq!(req.userinfos[0].re_delay, 5);
    }

    #[test]
    fn move_request_tolerates_coords() {
        // 管理端 MoveData 带 x/y，原版 protobuf 不带；两者都要能解
        let raw = r#"{"key":"k","userinfos":[{"id":1,"village":2,"area":1,"x":416,"y":167,"speed":100,"type":5}]}"#;
        let req: MoveRequest = serde_json::from_str(raw).unwrap();
        assert_eq!(req.userinfos[0].x, 416);
        assert_eq!(req.userinfos[0].speed, 100);
    }

    #[test]
    fn online_request_parses_store_info() {
        let raw = r#"{"key":"k","userinfos":[{"id":0,"uid":21,"storeOpen":1,"storeTitle":"收装备","disOpen":0,"disCost":0,"storeInfo":[{"index":2,"boxType":0,"boxIndex":1,"price":100,"count":1}]}]}"#;
        let req: OnlineRequest = serde_json::from_str(raw).unwrap();
        let u = &req.userinfos[0];
        assert_eq!(u.store_open, 1);
        assert_eq!(u.store_title, "收装备");
        assert_eq!(u.store_info.len(), 1);
        assert_eq!(u.store_info[0].price, 100);
    }

    #[test]
    fn state_accepts_both_name_and_number() {
        assert_eq!(
            RobotState::from_json(&serde_json::json!("RUN")),
            Some(RobotState::Run)
        );
        assert_eq!(
            RobotState::from_json(&serde_json::json!(3)),
            Some(RobotState::Run)
        );
        assert_eq!(RobotState::from_json(&serde_json::json!("run")), None);
    }
}
