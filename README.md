# Quickuuu

Quickuuu 是一款面向 Windows 的开源文本扩展（Text Expansion）工具，使用 Rust + Tauri 构建。它以「输入前缀 + 二级触发字符」的方式唤起短语菜单，将简短输入原地替换为预设的长文本、模板或带动态变量的内容，目标是复刻并改进 FastKeys 一类工具的核心使用体验。

- 许可证：MIT
- 平台：Windows 10 1809 及以上（依赖 WebView2 运行时，Win11 已内置）
- 当前版本：v0.3.0，已可运行，安装包见 Releases
- 技术栈：Rust + Tauri 2；前端为手写 HTML / CSS / JS，`dist/` 直接作为 Tauri 的 `frontendDist`，不需要打包器

## 核心特性

| 特性 | 说明 |
| --- | --- |
| 前缀触发 | 全局键入前缀字符 `u` 后紧接二级字符即可唤起对应短语组，无需快捷键组合 |
| 组与条目 | 短语以「组」为单位组织，一个组绑定一个二级字符；组内可含多条短语 |
| 单条直出 | 组内只有一条短语时，匹配后直接原地替换，不弹菜单 |
| 菜单选择 | 组内多条时弹出候选菜单，支持数字键、方向键 + 回车、鼠标点击三种选择方式 |
| 模糊过滤 | 菜单弹出后继续输入可对候选做模糊过滤，支持拼音首字母与全拼，输入有误也能命中 |
| 菜单超时 | 菜单打开后超过设定时间无操作自动关闭，且不注入任何内容 |
| 动态变量 | 短语内容支持日期、时间、剪贴板、光标等动态变量，注入时实时求值 |
| IME 友好 | 检测输入法合成态，中文输入过程中不误触发，这是与同类工具的主要差异点 |
| 窗口过滤 | 支持按进程名配置生效与排除名单，避免在特定程序中误触发 |
| 批量导入导出 | 支持 xlsx 模板批量导入导出短语，模板随程序分发 |
| 本地存储 | 配置与短语全部以 JSON 保存在本地用户目录，不依赖网络 |

## 触发模型

Quickuuu 使用两级触发，不使用组合快捷键：

```
用户键入：  u  +  s x
                 │   │
                 │   └── 二级触发字符：标识一个短语组（本组绑定 "sx"）
                 └────── 全局前缀字符：默认 u，可在设置中修改

组内 1 条  →  删除已键入的 "usx"，原地注入该条内容
组内 N 条  →  弹出候选菜单（定位在光标附近），用户选择后注入
```

规则要点：

- 二级触发字符长度 1–10 位，仅允许字母与数字（大小写不敏感，统一按小写匹配）。
- 前缀字符与二级字符必须在连续输入中构成，中间出现空格、标点、回车等中断字符即重置缓冲。
- 输入法处于合成态（拼音尚未上屏）时不进入匹配，避免中文输入被截断。
- 菜单打开后若超过设定时间无操作则自动关闭，且不注入任何内容。
- 触发串被完整删除后再注入，回删长度按实际键入字符数计算。

详细流程、状态机与边界规则见 [docs/交互规范.md](docs/交互规范.md)。

## 下载与使用

1. 打开仓库的 Releases 页面，下载对应版本的 `quickuuu-x.y.z.exe`。
2. 双击运行即可，免安装、无外部依赖（系统已带 WebView2 运行时）。
3. 主界面用于管理短语组与条目，短语与配置保存在本地用户目录的 JSON 文件中，不上传网络。
4. 在任意可编辑位置键入「前缀 + 二级字符」即可触发短语注入。

> 以管理员权限运行的窗口无法被普通权限进程注入文本，这是 Windows 完整性级别限制，遇到时请以相同权限启动 Quickuuu。

## 目录结构

```
Quickuuu/
├── .github/workflows/build.yml   # Windows 平台构建工作流
├── .vscode/                      # 编辑器工作区配置
├── dist/                         # 前端源码与资源（Tauri frontendDist）
│   ├── index.html                # 主界面入口
│   ├── menu.html                 # 候选菜单窗口入口
│   ├── js/                       # api.js / app.js / panels.js
│   └── styles/                   # base.css / app.css / item.css
├── docs/                         # 设计与规范文档
│   ├── 架构设计.md
│   ├── 数据模型.md
│   ├── 交互规范.md
│   ├── 界面设计.md
│   ├── 版本规范.md
│   ├── 批量导入导出规范.md
│   ├── 界面原型.html
│   └── evidence/                 # 各版本实测截图与验证记录
├── public/icons/                 # 前端静态图标资源
├── scripts/                      # 本地构建与测试脚本
│   ├── run-release.cmd           # release 构建，日志写 logs/build/release.log
│   ├── run-test.cmd              # 单元测试，日志写 logs/test/test.log
│   ├── _dbg.cmd                  # debug 构建
│   └── _dep.cmd                  # 添加依赖辅助
├── src-tauri/                    # Rust 侧（核心逻辑）
│   ├── src/
│   │   ├── hook/                 # 全局键盘钩子
│   │   ├── matcher/              # 缓冲区与匹配引擎
│   │   ├── inject/               # 文本注入
│   │   ├── model/                # 数据模型
│   │   ├── storage/              # 配置与短语持久化
│   │   ├── variable/             # 动态变量求值
│   │   ├── window/               # 窗口与焦点管理
│   │   ├── menu/                 # 候选菜单窗口
│   │   ├── state/                # 全局共享状态
│   │   ├── xlsx/                 # 批量导入导出解析
│   │   ├── single_instance.rs    # 单实例控制
│   │   ├── lib.rs                # 模块声明与命令注册
│   │   └── main.rs               # 进程入口
│   ├── capabilities/default.json # Tauri 权限声明
│   ├── icons/                    # 应用图标
│   ├── resources/templates/      # 批量导入 xlsx 模板
│   ├── build.rs
│   ├── Cargo.toml
│   ├── Cargo.lock
│   └── tauri.conf.json
├── logs/                         # 本地构建日志（已被 .gitignore 忽略）
├── releases/                     # 本地历史构建归档（已被忽略，发布走 Releases）
├── .editorconfig
├── .gitattributes
├── .gitignore
├── CHANGELOG.md
├── CONTRIBUTING.md
├── LICENSE
├── README.md
└── 目录说明.md
```

各目录与文件的职责、以及后续演进规划，见 [目录说明.md](目录说明.md)。

## 构建说明

### 环境要求

| 依赖 | 版本要求 | 说明 |
| --- | --- | --- |
| Windows | 10 1809+ / 11 | 需 WebView2 运行时（Win11 已内置） |
| Rust | stable 工具链，含 `x86_64-pc-windows-msvc` target | 通过 rustup 安装 |
| MSVC 构建工具 | Visual Studio 2022 Build Tools（含 C++ 桌面开发） | Rust 链接依赖 |

前端为手写 HTML / CSS / JS，**不需要 Node.js、pnpm 或任何前端打包工具**。

### 常用命令

在 `src-tauri/` 目录下执行：

```bash
cargo build              # 调试构建
cargo build --release    # 生产构建，可执行文件位于 src-tauri/target/release/quickuuu.exe
cargo test               # 单元测试
```

也可以直接使用仓库自带脚本（脚本按自身位置推导仓库根目录，可在任意路径调用，日志写入 `logs/`）：

```bat
scripts\run-release.cmd   :: release 构建
scripts\run-test.cmd      :: 单元测试
scripts\_dbg.cmd          :: debug 构建
```

> 若 Rust 工具链未加入系统 PATH（例如安装在自定义目录），在运行脚本前先设置 `CARGO_HOME` 与 `RUSTUP_HOME` 环境变量。

### 开发注意事项

- 全局键盘钩子与文本注入涉及系统输入栈，调试时建议先在独立测试机上运行。
- 以管理员权限运行的目标窗口无法被普通权限进程注入文本，这是 Windows 的完整性级别限制，不是缺陷。
- 钩子回调内必须保持极短耗时，任何阻塞都会造成全系统输入卡顿。

## 发布流程

1. 按 [docs/版本规范.md](docs/版本规范.md) 更新 `src-tauri/Cargo.toml` 与 `src-tauri/tauri.conf.json` 中的版本号，并在 `CHANGELOG.md` 记录变更。
2. 执行 `scripts\run-release.cmd` 构建，产物为 `src-tauri/target/release/quickuuu.exe`。
3. 将产物重命名为 `quickuuu-x.y.z.exe`，连同 CHANGELOG 摘要发布到 GitHub Releases。
4. 打 tag `vX.Y.Z` 并推送，CI 工作流会同步执行 Windows 构建校验。

## 文档索引

| 文档 | 内容 |
| --- | --- |
| [docs/架构设计.md](docs/架构设计.md) | 钩子线程模型、缓冲区与匹配引擎、IME 合成态检测、文本注入、窗口过滤 |
| [docs/数据模型.md](docs/数据模型.md) | 组与条目的 JSON 结构、配置项、动态变量清单 |
| [docs/交互规范.md](docs/交互规范.md) | 触发流程、菜单选择方式、模糊过滤、边界规则 |
| [docs/批量导入导出规范.md](docs/批量导入导出规范.md) | xlsx 模板结构、导入校验规则与导出字段映射 |
| [docs/版本规范.md](docs/版本规范.md) | 三位版本号的升级判定规则与发布流程 |
| [docs/界面设计.md](docs/界面设计.md) | 五视图设计说明与 Win11 Fluent 配色规范 |
| [CONTRIBUTING.md](CONTRIBUTING.md) | 贡献流程、提交信息与代码规范 |
| [CHANGELOG.md](CHANGELOG.md) | 版本变更记录 |

## 许可证

本项目采用 [MIT 许可证](LICENSE) 发布，Copyright (c) 2026 Quickuuu Contributors。