(function () {
  "use strict";

  function inv(cmd, args) {
    var core = (window.__TAURI__ || {}).core;
    if (!core || !core.invoke) {
      return Promise.reject(new Error("Tauri 运行时不可用"));
    }
    return core.invoke(cmd, args || {});
  }

  var API = {
    snapshot: function () { return inv("cmd_state_snapshot"); },
    getGroups: function () { return inv("cmd_get_groups"); },
    getSettings: function () { return inv("cmd_get_settings"); },
    hookStatus: function () { return inv("cmd_hook_status"); },
    startHook: function () { return inv("cmd_start_hook"); },
    stopHook: function () { return inv("cmd_stop_hook"); },
    paths: function () { return inv("cmd_paths"); },

    upsertGroup: function (group) { return inv("cmd_upsert_group", { group: group }); },
    deleteGroup: function (id) { return inv("cmd_delete_group", { groupId: id }); },
    setGroupEnabled: function (id, enabled) {
      return inv("cmd_set_group_enabled", { groupId: id, enabled: enabled });
    },
    upsertItem: function (groupId, item) {
      return inv("cmd_upsert_item", { groupId: groupId, item: item });
    },
    deleteItem: function (groupId, itemId) {
      return inv("cmd_delete_item", { groupId: groupId, itemId: itemId });
    },
    saveSettings: function (settings) { return inv("cmd_save_settings", { settings: settings }); },

    exportGroups: function () { return inv("cmd_export_groups"); },
    exportGroupsFile: function () { return inv("cmd_export_groups_file"); },
    importPreview: function (json) { return inv("cmd_import_preview", { json: json }); },
    importApply: function (json) { return inv("cmd_import_apply", { json: json }); },
    exportXlsx: function () { return inv("cmd_export_groups_xlsx"); },
    importPreviewXlsx: function (bytes) { return inv("cmd_import_preview_xlsx", { bytes: bytes }); },
    importApplyXlsx: function (bytes) { return inv("cmd_import_apply_xlsx", { bytes: bytes }); },
    exportDiagnostics: function () { return inv("cmd_export_diagnostics"); },
    revealPath: function (p) { return inv("cmd_reveal_path", { path: p }); },

    simulate: function (input) { return inv("cmd_simulate", { input: input }); },
    previewVars: function (template) { return inv("cmd_preview_variables", { template: template }); },
    // 编译期固定写入二进制的 Unix 秒时间戳（状态栏版本号彩蛋第一段使用）
    buildStamp: function () { return inv("cmd_build_stamp"); }
  };

  function uid(prefix) {
    var rnd = Math.random().toString(36).slice(2, 8);
    return (prefix || "id") + "_" + Date.now().toString(36) + rnd;
  }

  function nowIso() { return new Date().toISOString(); }

  function fmtTime(iso) {
    if (!iso) { return "—"; }
    var d = new Date(iso);
    if (isNaN(d.getTime())) { return iso; }
    var p = function (n) { return n < 10 ? "0" + n : "" + n; };
    return d.getFullYear() + "-" + p(d.getMonth() + 1) + "-" + p(d.getDate()) +
      " " + p(d.getHours()) + ":" + p(d.getMinutes());
  }

  function esc(s) {
    return String(s == null ? "" : s)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  window.Api = API;
  window.U = { uid: uid, nowIso: nowIso, fmtTime: fmtTime, esc: esc };
})();
