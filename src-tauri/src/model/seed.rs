//! 内置示例短语组（首次启动且无配置文件时写入）。
//!
//! 用途：用户拿到程序首次运行、本地尚无 `groups.json` 时，也能立刻看到一份
//! 可用的示例数据，而不是空白列表。示例覆盖签名、常用回复、日期变量、
//! 地址、工作模板五类高频场景，便于用户照着改成自己的内容。
//!
//! 约束：示例内容必须是通用占位信息（虚构人名、示例手机号、示例地址、
//! 日期变量），不得包含任何真实业务数据。

use super::{Group, GroupsFile, Item, ItemStats, SCHEMA_VERSION};

/// 构造一个示例条目。
fn new_item(order: i64, label: &str, content: &str, stamp: &str) -> Item {
    Item {
        id: uuid::Uuid::new_v4().to_string(),
        label: label.to_string(),
        content: content.to_string(),
        remark: None,
        enabled: true,
        order,
        hotkey_hint: None,
        completion: false,
        created_at: stamp.to_string(),
        updated_at: stamp.to_string(),
        stats: ItemStats::default(),
    }
}

/// 构造一个示例组。
fn new_group(
    order: i64,
    trigger: &str,
    name: &str,
    description: &str,
    stamp: &str,
    items: Vec<Item>,
) -> Group {
    Group {
        id: uuid::Uuid::new_v4().to_string(),
        trigger: trigger.to_string(),
        name: name.to_string(),
        description: Some(description.to_string()),
        enabled: true,
        order,
        created_at: stamp.to_string(),
        updated_at: stamp.to_string(),
        items,
    }
}

/// 内置示例短语组：5 组，覆盖签名 / 回复 / 日期变量 / 地址 / 工作模板。
pub fn demo_groups() -> GroupsFile {
    let stamp = chrono::Local::now().to_rfc3339();

    let signature = new_group(
        1,
        "sig",
        "邮件签名",
        "邮件、消息末尾的常用署名",
        &stamp,
        vec![
            new_item(1, "简短署名", "李雷", &stamp),
            new_item(
                2,
                "标准签名",
                "李雷\n产品部 · 项目经理\n手机：138-0000-0000\n邮箱：lilei@example.com",
                &stamp,
            ),
            new_item(
                3,
                "英文签名",
                "Best regards,\nLi Lei\nProduct Dept. | Project Manager\nMobile: +86 138-0000-0000",
                &stamp,
            ),
        ],
    );

    let reply = new_group(
        2,
        "rep",
        "常用回复",
        "日常沟通里的高频话术",
        &stamp,
        vec![
            new_item(
                1,
                "收到",
                "收到，我这边会尽快处理，有进展第一时间同步。",
                &stamp,
            ),
            new_item(2, "稍后回复", "我确认一下，稍后回复你。", &stamp),
            new_item(3, "会议确认", "时间地点没问题，我准时参加。", &stamp),
            new_item(4, "表示感谢", "感谢支持，辛苦了！", &stamp),
        ],
    );

    let datetime = new_group(
        3,
        "dt",
        "日期时间",
        "演示动态变量，插入时自动替换为当前时间",
        &stamp,
        vec![
            new_item(1, "今天日期", "{date}", &stamp),
            new_item(2, "当前时间", "{time_short}", &stamp),
            new_item(3, "今天星期", "{weekday}", &stamp),
            new_item(4, "完整时间", "{datetime}", &stamp),
        ],
    );

    let address = new_group(
        4,
        "addr",
        "地址信息",
        "收货地址、常用地点等固定文本",
        &stamp,
        vec![
            new_item(
                1,
                "收货信息",
                "收件人：李雷\n手机：138-0000-0000\n地址：示例省示例市示例区示例路 1 号",
                &stamp,
            ),
            new_item(
                2,
                "办公地址",
                "示例市示例区示例路 1 号 A 座 10 层",
                &stamp,
            ),
        ],
    );

    let work = new_group(
        5,
        "wk",
        "工作模板",
        "待办、周报、会议记录等结构化模板",
        &stamp,
        vec![
            new_item(1, "今日待办", "【今日待办】\n1. \n2. \n3. ", &stamp),
            new_item(2, "周报开头", "本周工作完成情况：\n1. ", &stamp),
            new_item(
                3,
                "会议记录",
                "【会议记录】\n时间：{datetime}\n参会：\n议题：\n结论：\n待办：",
                &stamp,
            ),
        ],
    );

    GroupsFile {
        schema_version: SCHEMA_VERSION,
        revision: 0,
        groups: vec![signature, reply, datetime, address, work],
    }
}
