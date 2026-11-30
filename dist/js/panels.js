(function () {
  "use strict";

  var esc = window.U.esc;
  var $ = function (id) { return document.getElementById(id); };

  function textField(label, path, val, hint) {
    return '<div class="field"><label>' + esc(label) + '</label>' +
      '<input type="text" data-k="' + path + '" value="' + esc(val) + '" spellcheck="false" />' +
      (hint ? '<div class="hint">' + esc(hint) + '</div>' : '') + '</div>';
  }

  function numField(label, path, val, hint) {
    return '<div class="field"><label>' + esc(label) + '</label>' +
      '<input type="number" data-k="' + path + '" value="' + val + '" />' +
      (hint ? '<div class="hint">' + esc(hint) + '</div>' : '') + '</div>';
  }

  function selectField(label, path, val, opts, hint) {
    var o = opts.map(function (it) {
      return '<option value="' + esc(it[0]) + '"' + (it[0] === val ? " selected" : "") + '>' + esc(it[1]) + '</option>';
    }).join("");
    return '<div class="field"><label>' + esc(label) + '</label>' +
      '<select data-k="' + path + '">' + o + '</select>' +
      (hint ? '<div class="hint">' + esc(hint) + '</div>' : '') + '</div>';
  }

  function switchRow(label, path, checked, hint) {
    return '<div class="inline-switch"><div class="txt">' + esc(label) +
      (hint ? '<small>' + esc(hint) + '</small>' : '') + '</div>' +
      '<button class="switch" role="switch" data-k="' + path + '" aria-checked="' + (checked ? "true" : "false") + '"></button></div>';
  }

  function renderSettings() {
    var s = window.App.settings;
    var root = $("settings-root");
    if (!s) {
      root.innerHTML = '<p class="muted">设置尚未加载完成，请稍候重试。</p>';
      return;
    }
    var t = s.trigger, b = s.behavior, sc = s.scope, ap = s.appearance, st = s.startup, dg = s.diagnostics;

    root.innerHTML =
      '<div class="setting-group"><h3>触发</h3>' +
      textField("前缀字符", "trigger.prefix_char", t.prefix_char, "按下该键进入扩展状态，默认 u") +
      numField("二级字符最大长度", "trigger.second_char_max_len", t.second_char_max_len, "限制分组触发字符的长度，1-10") +
      '</div>' +
      '<div class="setting-group"><h3>行为</h3>' +
      '<div class="field-row">' +
      numField("缓冲重置 (ms)", "behavior.buffer_reset_ms", b.buffer_reset_ms, "超时未继续输入则清空缓存") +
      numField("菜单超时 (ms)", "behavior.menu_timeout_ms", b.menu_timeout_ms, "候选菜单自动关闭时间") +
      '</div>' +
      '<div class="field-row">' +
      numField("菜单最多条目", "behavior.menu_max_items", b.menu_max_items, "") +
      numField("输入法保护 (ms)", "behavior.ime_guard_ms", b.ime_guard_ms, "检测到合成态时的等待时间") +
      '</div>' +
      switchRow("模糊筛选", "behavior.fuzzy_filter", b.fuzzy_filter, "菜单内输入时按子序列匹配") +
      switchRow("密码框跳过", "behavior.skip_password_fields", b.skip_password_fields, "在密码输入框中不触发") +
      '</div>' +
      '<div class="setting-group"><h3>生效范围</h3>' +
      selectField("范围模式", "scope.mode", sc.mode, [
        ["all", "全部应用"],
        ["include", "仅白名单"],
        ["exclude", "排除黑名单"]
      ], "") +
      '<div class="field"><label>进程清单</label>' +
      '<textarea data-k="scope.process_list" placeholder="每行一个进程名，例如 chrome.exe">' +
      esc((sc.process_list || []).join("\n")) + '</textarea>' +
      '<div class="hint">仅在白名单或黑名单模式下生效。</div></div>' +
      '</div>' +
      '<div class="setting-group"><h3>外观</h3>' +
      selectField("主题", "appearance.theme", ap.theme, [
        ["system", "跟随系统"],
        ["light", "浅色"],
        ["dark", "深色"]
      ], "") +
      '<div class="field-row">' +
      numField("菜单宽度", "appearance.menu_width", ap.menu_width, "") +
      numField("菜单最大高度", "appearance.menu_max_height", ap.menu_max_height, "") +
      '</div>' +
      numField("菜单不透明度 (%)", "appearance.menu_opacity", ap.menu_opacity, "60-100") +
      switchRow("显示序号", "appearance.menu_show_index", ap.menu_show_index, "候选前显示 1-9 数字") +
      '</div>' +
      '<div class="setting-group"><h3>启动</h3>' +
      switchRow("开机自启", "startup.run_at_login", st.run_at_login, "") +
      switchRow("启动后最小化", "startup.start_minimized", st.start_minimized, "") +
      '</div>' +
      '<div class="setting-group"><h3>诊断</h3>' +
      selectField("日志级别", "diagnostics.log_level", dg.log_level, [
        ["error", "error"],
        ["warn", "warn"],
        ["info", "info"],
        ["debug", "debug"],
        ["trace", "trace"]
      ], "") +
      switchRow("记录钩子事件", "diagnostics.trace_hook_events", dg.trace_hook_events, "排查时开启，平时建议关闭") +
      '</div>' +
      '<div class="row-actions"><button class="btn accent" id="btn-save-settings">保存设置</button>' +
      '<button class="btn" id="btn-reload-settings">还原为已保存值</button></div>';

    Array.prototype.forEach.call(root.querySelectorAll(".switch"), function (sw) {
      sw.addEventListener("click", function () {
        sw.setAttribute("aria-checked", sw.getAttribute("aria-checked") === "true" ? "false" : "true");
      });
    });
    $("btn-save-settings").addEventListener("click", saveSettings);
    $("btn-reload-settings").addEventListener("click", function () {
      window.Api.getSettings().then(function (s2) {
        window.App.settings = s2;
        renderSettings();
        window.App.toast("已还原", "ok");
      });
    });
  }

  function setPath(obj, path, val) {
    var parts = path.split(".");
    var cur = obj;
    for (var i = 0; i < parts.length - 1; i++) { cur = cur[parts[i]]; }
    cur[parts[parts.length - 1]] = val;
  }

  function saveSettings() {
    var base = JSON.parse(JSON.stringify(window.App.settings));
    Array.prototype.forEach.call(document.querySelectorAll("#settings-root [data-k]"), function (el) {
      var path = el.getAttribute("data-k");
      var v;
      if (el.classList.contains("switch")) {
        v = el.getAttribute("aria-checked") === "true";
      } else if (el.tagName === "TEXTAREA") {
        v = el.value.split(/\r?\n/).map(function (x) { return x.trim(); }).filter(Boolean);
      } else if (el.type === "number") {
        v = parseInt(el.value, 10);
        if (isNaN(v)) { v = 0; }
      } else {
        v = el.value;
      }
      setPath(base, path, v);
    });

    window.Api.saveSettings(base).then(function (s) {
      window.App.settings = s;
      window.App.renderGroupList();
      window.App.toast("设置已保存", "ok");
    }).catch(function (e) {
      window.App.toast("保存失败：" + e, "err");
    });
  }

  /* ---------- 导入导出 ---------- */

  var pending = null; // { kind: "json" | "xlsx", data: 文本或字节数组 }

  function showPreview(res, job) {
    pending = job;
    var r = res.report || {};
    var warns = res.warnings || [];
    var box = $("import-preview");
    box.hidden = false;
    box.innerHTML =
      '<div class="import-summary">' +
      '<span>新增分组 <b>' + (r.added_groups || 0) + '</b></span>' +
      '<span>覆盖分组 <b>' + (r.updated_groups || 0) + '</b></span>' +
      '<span>新增条目 <b>' + (r.added_items || 0) + '</b></span>' +
      '<span>覆盖条目 <b>' + (r.updated_items || 0) + '</b></span>' +
      '</div>' +
      (warns.length
        ? '<ul class="import-warnings">' + warns.map(function (w) {
            return '<li>' + esc(w) + '</li>';
          }).join('') + '</ul>'
        : '') +
      '<div class="row-actions">' +
      '<button class="btn accent" id="btn-import-apply">应用到当前库</button>' +
      '<button class="btn ghost" id="btn-import-cancel">放弃</button>' +
      '</div>';

    $("btn-import-cancel").addEventListener("click", function () {
      pending = null;
      box.hidden = true;
      box.innerHTML = "";
    });
    $("btn-import-apply").addEventListener("click", function () {
      if (!pending) { return; }
      var job = pending;
      var task = job.kind === "xlsx"
        ? window.Api.importApplyXlsx(job.data)
        : window.Api.importApply(job.data);
      task.then(function (out) {
        var rep = out.report || {};
        window.Api.getGroups().then(function (file) {
          window.App.applyGroups(file);
        });
        box.hidden = true;
        box.innerHTML = "";
        pending = null;
        window.App.toast(
          "导入完成：分组 +" + (rep.added_groups || 0) + "/~" + (rep.updated_groups || 0) +
          "，条目 +" + (rep.added_items || 0) + "/~" + (rep.updated_items || 0), "ok");
      }).catch(function (e) {
        window.App.toast("导入失败：" + e, "err");
      });
    });
  }

  function pickBackup() {
    var input = document.createElement("input");
    input.type = "file";
    input.accept = ".json,.xlsx,application/json,application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
    input.addEventListener("change", function () {
      var f = input.files && input.files[0];
      if (!f) { return; }
      var isXlsx = /\.xlsx$/i.test(f.name || "");
      var reader = new FileReader();
      reader.onload = function () {
        if (isXlsx) {
          var bytes = Array.prototype.slice.call(new Uint8Array(reader.result));
          window.Api.importPreviewXlsx(bytes).then(function (res) {
            showPreview(res, { kind: "xlsx", data: bytes });
          }).catch(function (e) {
            window.App.toast("校验失败：" + e, "err");
          });
        } else {
          var txt = String(reader.result || "");
          window.Api.importPreview(txt).then(function (res) {
            showPreview(res, { kind: "json", data: txt });
          }).catch(function (e) {
            window.App.toast("校验失败：" + e, "err");
          });
        }
      };
      if (isXlsx) {
        reader.readAsArrayBuffer(f);
      } else {
        reader.readAsText(f, "utf-8");
      }
    });
    input.click();
  }

  function doExport() {
    window.Api.exportXlsx().then(function (out) {
      var p = out.path;
      window.App.toast(
        "已导出 " + (out.groups || 0) + " 个组、" + (out.items || 0) + " 条条目到 " + p +
        (out.fallback ? "（软件目录不可写，已存到文档目录）" : ""), "ok");
      var host = document.querySelector("#pane-io .section:last-child .row-actions");
      if (!host) { return; }
      var old = document.getElementById("btn-reveal-export");
      if (old) { old.parentNode.removeChild(old); }
      var b = document.createElement("button");
      b.className = "btn";
      b.id = "btn-reveal-export";
      b.textContent = "在文件夹中显示";
      b.addEventListener("click", function () {
        window.Api.revealPath(p).catch(function (e) { window.App.toast("" + e, "err"); });
      });
      host.appendChild(b);
    }).catch(function (e) { window.App.toast("导出失败：" + e, "err"); });
  }

  /* ---------- 诊断 ---------- */

  function loadDiag() {
    window.Api.paths().then(function (p) {
      var rows = [
        ["版本", p.version],
        ["钩子状态", p.hooked ? "运行中" : "未运行"],
        ["分组 / 条目", p.group_count + " / " + p.item_count],
        ["数据目录", p.data_dir],
        ["分组文件", p.groups_file],
        ["设置文件", p.settings_file],
        ["备份目录", p.backups_dir],
        ["日志目录", p.logs_dir],
        ["导出目录", p.export_dir]
      ];
      $("diag-grid").innerHTML = rows.map(function (r) {
        return '<div class="k">' + esc(r[0]) + '</div><div class="v">' + esc(r[1]) + '</div>';
      }).join("");
      var v = $("state-version");
      if (v) { v.textContent = "v" + p.version; }
      var btnRow = document.getElementById("diag-actions");
      if (!btnRow) {
        var sec = document.querySelector("#pane-diag .section");
        var wrap = document.createElement("div");
        wrap.className = "row-actions";
        wrap.id = "diag-actions";
        wrap.innerHTML = '<button class="btn" id="btn-export-diag">导出诊断包</button>' +
          '<button class="btn" id="btn-open-logs">打开日志目录</button>' +
          '<button class="btn" id="btn-open-data2">打开数据目录</button>';
        sec.appendChild(wrap);
        $("btn-export-diag").addEventListener("click", function () {
          window.Api.exportDiagnostics().then(function (p2) {
            window.App.toast("诊断包已生成：" + p2, "ok");
          }).catch(function (e) { window.App.toast("生成失败：" + e, "err"); });
        });
        $("btn-open-logs").addEventListener("click", function () {
          window.Api.revealPath(p.logs_dir).catch(function (e) { window.App.toast("" + e, "err"); });
        });
        $("btn-open-data2").addEventListener("click", function () {
          window.Api.revealPath(p.data_dir).catch(function (e) { window.App.toast("" + e, "err"); });
        });
      }
    }).catch(function (e) { window.App.toast("读取路径失败：" + e, "err"); });
  }

  function bindDiag() {
    $("btn-simulate").addEventListener("click", function () {
      var v = $("sim-input").value.trim();
      if (!v) { return; }
      window.Api.simulate(v).then(function (r) {
        $("sim-output").textContent = JSON.stringify(r, null, 2);
      }).catch(function (e) { $("sim-output").textContent = "失败：" + e; });
    });
    $("btn-preview-vars").addEventListener("click", function () {
      var v = $("var-input").value;
      window.Api.previewVars(v).then(function (r) {
        $("var-output").textContent = JSON.stringify(r, null, 2);
      }).catch(function (e) { $("var-output").textContent = "失败：" + e; });
    });
  }

  var inited = false;

  var Panels = {
    init: function () {
      if (inited) { return; }
      inited = true;
      $("btn-import-pick").addEventListener("click", pickBackup);
      $("btn-export").addEventListener("click", doExport);
      $("btn-open-data").addEventListener("click", function () {
        window.Api.paths().then(function (p) {
          window.Api.revealPath(p.data_dir).catch(function (e) { window.App.toast("" + e, "err"); });
        });
      });
      bindDiag();
      loadDiag();
    },
    onView: function (v) {
      if (v === "settings") { renderSettings(); }
      if (v === "diag") { loadDiag(); }
    }
  };

  window.Panels = Panels;
})();
