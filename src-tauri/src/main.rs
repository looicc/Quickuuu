// 双击启动时不弹出命令行黑窗：Windows 目标下无论 debug 还是 release 一律使用 GUI 子系统。
// 运行期日志不再依赖控制台，统一写入数据目录下的 logs 日志文件（见 lib.rs 的 log 函数）。
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    quickuuu_lib::run()
}
