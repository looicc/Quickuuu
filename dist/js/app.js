(function () {
  "use strict";

  var esc = window.U.esc;
  var fmtTime = window.U.fmtTime;
  var uid = window.U.uid;
  var nowIso = window.U.nowIso;

  var App = {
    groups: [],
    settings: null,
    currentGroupId: null,
    view: "items",
    itemFilter: "all",
    groupSearch: "",
    itemSearch: "",
    hook: { running: false, hooked: false, phase: "" },
    polling: null
  };

  var $ = function (id) { return document.getElementById(id); };

  function toast(msg, kind) {
    var wrap = $("toast-wrap");
    var el = document.createElement("div");
    el.className = "toast" + (kind ? " " + kind : "");
    el.textContent = msg;
    wrap.appendChild(el);
    setTimeout(function () {
      el.style.opacity = "0";
      setTimeout(function () { el.remove(); }, 240);
    }, 2400);
  }

  function currentGroup() {
    var gid = App.currentGroupId;
    for (var i = 0; i < App.groups.length; i++) {
      if (App.groups[i].id === gid) { return App.groups[i]; }
    }
    return null;
  }

  function applyGroups(file) {
    if (!file) { return; }
    App.groups = (file.groups || []).slice().sort(function (a, b) { return a.order - b.order; });
    if (!currentGroup() && App.groups.length) {
      App.currentGroupId = App.groups[0].id;
    }
    renderGroupList();
    renderItems();
  }

  function loadAll() {
    return Promise.all([window.Api.getGroups(), window.Api.getSettings(), window.Api.hookStatus()])
      .then(function (r) {
        App.settings = r[1] || null;
        App.hook.running = (r[2] === "running");
        applyGroups(r[0]);
        return refreshHook();
      })
      .catch(function (e) {
        toast("加载失败：" + e, "err");
      });
  }

  function refreshHook() {
    return window.Api.snapshot().then(function (s) {
      if (!s) { return; }
      App.hook.running = !!s.hooked;
      App.hook.phase = s.phase || "";
      $("hook-status").setAttribute("data-state", s.hooked ? "running" : "stopped");
      $("hook-status-text").textContent = s.hooked ? "运行中" : "未运行";
      $("btn-toggle-hook").textContent = s.hooked ? "停止钩子" : "启动钩子";
      var g = currentGroup();
      var n = g ? (g.items || []).length : 0;
      $("state-summary").textContent =
        "分组 " + App.groups.length + " 个 · 当前 " + n + " 条 · 阶段 " + (s.phase || "-") +
        (s.second_chars ? " · 缓存 " + s.second_chars : "");
    }).catch(function () {});
  }

  function renderGroupList() {
    var box = $("group-list");
    var kw = App.groupSearch.trim().toLowerCase();
    var list = App.groups.filter(function (g) {
      if (!kw) { return true; }
      return (g.name || "").toLowerCase().indexOf(kw) >= 0 ||
        (g.trigger || "").toLowerCase().indexOf(kw) >= 0;
    });
    if (!list.length) {
      box.innerHTML = '<div class="empty"><p class="muted">没有匹配的分组</p></div>';
      return;
    }
    box.innerHTML = list.map(function (g) {
      var cls = "group-row" + (g.id === App.currentGroupId ? " is-active" : "") + (g.enabled ? "" : " is-off");
      var cnt = (g.items || []).length;
      return '<div class="' + cls + '" data-gid="' + esc(g.id) + '">' +
        '<div class="group-row-main">' +
        '<div class="group-name">' + esc(g.name) + '</div>' +
        '<div class="group-meta">' + cnt + ' 条' + (g.description ? " · " + esc(g.description) : "") + '</div>' +
        '</div>' +
        '<span class="trigger-tag">' + esc(App.prefix()) + esc(g.trigger) + '</span>' +
        '</div>';
    }).join("");
  }

  App.prefix = function () {
    return (App.settings && App.settings.trigger && App.settings.trigger.prefix_char) || "u";
  };

  function renderItems() {
    var g = currentGroup();
    var box = $("item-list");
    var empty = $("item-empty");
    $("view-title").textContent = g ? g.name : "条目";
    $("view-desc").textContent = g
      ? ("触发：" + App.prefix() + g.trigger + (g.description ? " · " + g.description : ""))
      : "先在左侧选择或新建一个分组";

    if (!g) {
      box.innerHTML = "";
      empty.hidden = false;
      empty.querySelector(".empty-title").textContent = "还没有分组";
      return;
    }

    var kw = App.itemSearch.trim().toLowerCase();
    var items = (g.items || []).slice().sort(function (a, b) { return a.order - b.order; })
      .filter(function (it) {
        if (App.itemFilter === "enabled" && !it.enabled) { return false; }
        if (App.itemFilter === "disabled" && it.enabled) { return false; }
        if (!kw) { return true; }
        return (it.label || "").toLowerCase().indexOf(kw) >= 0 ||
          (it.content || "").toLowerCase().indexOf(kw) >= 0 ||
          (it.remark || "").toLowerCase().indexOf(kw) >= 0;
      });

    if (!items.length) {
      box.innerHTML = "";
      empty.hidden = false;
      empty.querySelector(".empty-title").textContent = "这个分组还没有条目";
      return;
    }
    empty.hidden = true;

    box.innerHTML = items.map(function (it) {
      var st = it.stats || {};
      return '<div class="item-card' + (it.enabled ? "" : " is-off") + '" data-iid="' + esc(it.id) + '">' +
        '<div class="item-top">' +
        '<span class="item-label">' + esc(it.label) + '</span>' +
        (it.hotkey_hint ? '<span class="item-badge">' + esc(it.hotkey_hint) + '</span>' : '') +
        (it.enabled ? '' : '<span class="item-badge">已停用</span>') +
        '</div>' +
        '<div class="item-content">' + esc(it.content) + '</div>' +
        '<div class="item-foot">' +
        '<span>使用 ' + (st.use_count || 0) + ' 次</span>' +
        '<span>' + (st.last_used_at ? fmtTime(st.last_used_at) : "从未使用") + '</span>' +
        '<span class="grow"></span>' +
        '<span class="item-acts">' +
        '<button class="mini-btn" data-act="toggle">' + (it.enabled ? "停用" : "启用") + '</button>' +
        '<button class="mini-btn danger" data-act="del">删除</button>' +
        '</span>' +
        '</div>' +
        '</div>';
    }).join("");
  }

  /* ---------- drawer ---------- */

  function openDrawer(title, bodyHtml, footHtml) {
    $("drawer-title").textContent = title;
    $("drawer-body").innerHTML = bodyHtml;
    $("drawer-foot").innerHTML = footHtml || "";
    $("drawer-mask").hidden = false;
    $("drawer").hidden = false;
    requestAnimationFrame(function () {
      $("drawer-mask").classList.add("is-open");
      $("drawer").classList.add("is-open");
    });
  }

  function closeDrawer() {
    $("drawer-mask").classList.remove("is-open");
    $("drawer").classList.remove("is-open");
    setTimeout(function () {
      $("drawer-mask").hidden = true;
      $("drawer").hidden = true;
      $("drawer-body").innerHTML = "";
      $("drawer-foot").innerHTML = "";
    }, 240);
  }

  function groupDrawer(group) {
    var isNew = !group;
    var g = group || {
      id: "", trigger: "", name: "", description: "", enabled: true,
      order: App.groups.length, items: []
    };
    var html =
      '<div class="field"><label>分组名称</label>' +
      '<input type="text" id="f-name" value="' + esc(g.name) + '" placeholder="例如 影城常用回复" /></div>' +
      '<div class="field"><label>触发字符</label>' +
      '<input type="text" id="f-trigger" value="' + esc(g.trigger) + '" placeholder="1-10 位小写字母或数字" maxlength="10" spellcheck="false" />' +
      '<div class="hint">完整触发为「' + esc(App.prefix()) + '」+ 该字符，例如 ' + esc(App.prefix()) + (g.trigger || "sx") + '。</div></div>' +
      '<div class="field"><label>描述</label>' +
      '<input type="text" id="f-desc" value="' + esc(g.description || "") + '" placeholder="可选，用于识别分组用途" /></div>' +
      '<div class="field"><label>排序</label>' +
      '<input type="number" id="f-order" value="' + (g.order || 0) + '" min="0" /></div>' +
      '<div class="inline-switch"><div class="txt">启用该分组<small>停用后触发字符不会弹出菜单</small></div>' +
      '<button class="switch" id="f-enabled" role="switch" aria-checked="' + (g.enabled ? "true" : "false") + '"></button></div>';

    var foot = '<button class="btn ghost" id="drawer-cancel">取消</button>' +
      (isNew ? '' : '<button class="btn danger" id="drawer-del-group">删除分组</button>') +
      '<button class="btn accent" id="drawer-save-group">保存</button>';

    openDrawer(isNew ? "新建分组" : "编辑分组", html, foot);

    var sw = $("f-enabled");
    sw.addEventListener("click", function () {
      sw.setAttribute("aria-checked", sw.getAttribute("aria-checked") === "true" ? "false" : "true");
    });
    $("drawer-cancel").addEventListener("click", closeDrawer);

    if (!isNew) {
      $("drawer-del-group").addEventListener("click", function () {
        delGroup(g);
      });
    }

    $("drawer-save-group").addEventListener("click", function () {
      var name = $("f-name").value.trim();
      var trigger = $("f-trigger").value.trim().toLowerCase();
      if (!name) { toast("请填写分组名称", "err"); return; }
      if (!/^[a-z0-9]{1,10}$/.test(trigger)) {
        toast("触发字符需为 1-10 位小写字母或数字", "err");
        return;
      }
      var dup = App.groups.some(function (x) { return x.trigger === trigger && x.id !== g.id; });
      if (dup) { toast("触发字符已被其他分组占用", "err"); return; }

      var payload = {
        id: g.id || uid("grp"),
        trigger: trigger,
        name: name,
        description: $("f-desc").value.trim() || null,
        enabled: sw.getAttribute("aria-checked") === "true",
        order: parseInt($("f-order").value, 10) || 0,
        created_at: g.created_at || nowIso(),
        updated_at: nowIso(),
        items: g.items || []
      };
      window.Api.upsertGroup(payload).then(function (file) {
        App.currentGroupId = payload.id;
        applyGroups(file);
        closeDrawer();
        toast("分组已保存", "ok");
      }).catch(function (e) { toast("保存失败：" + e, "err"); });
    });
  }

  function delGroup(g) {
    window.Api.deleteGroup(g.id).then(function (file) {
      if (App.currentGroupId === g.id) { App.currentGroupId = null; }
      applyGroups(file);
      closeDrawer();
      toast("已删除分组「" + g.name + "」", "ok");
    }).catch(function (e) { toast("删除失败：" + e, "err"); });
  }

  function itemDrawer(group, item) {
    var isNew = !item;
    var it = item || {
      id: "", label: "", content: "", remark: "", enabled: true,
      order: (group.items || []).length, hotkey_hint: "", completion: false, stats: { use_count: 0 }
    };
    if (!it.stats) { it.stats = { use_count: 0 }; }

    var html =
      '<div class="field"><label>名称</label>' +
      '<input type="text" id="f-label" value="' + esc(it.label) + '" placeholder="菜单里显示的名称" /></div>' +
      '<div class="field"><label>内容</label>' +
      '<textarea id="f-content" placeholder="触发后注入的文本，支持 {date}、{time} 等变量">' + esc(it.content) + '</textarea>' +
      '<div class="hint">支持变量：{date} {time} {datetime} {clipboard} 等，可在诊断页预览。</div></div>' +
      '<div class="field"><label>备注</label>' +
      '<input type="text" id="f-remark" value="' + esc(it.remark || "") + '" placeholder="可选，给自己看的说明" /></div>' +
      '<div class="field-row">' +
      '<div class="field"><label>排序</label><input type="number" id="f-order" value="' + (it.order || 0) + '" min="0" /></div>' +
      '<div class="field"><label>快捷键提示</label><input type="text" id="f-hint" value="' + esc(it.hotkey_hint || "") + '" placeholder="可选" /></div>' +
      '</div>' +
      '<div class="inline-switch"><div class="txt">启用该条目<small>停用后不出现在菜单候选里</small></div>' +
      '<button class="switch" id="f-enabled" role="switch" aria-checked="' + (it.enabled ? "true" : "false") + '"></button></div>' +
      (isNew ? '' :
        '<div class="field" style="margin-top:14px"><label>使用统计</label>' +
        '<div class="hint">使用 ' + (it.stats.use_count || 0) + ' 次 · 最近 ' + (it.stats.last_used_at ? fmtTime(it.stats.last_used_at) : "从未使用") + '</div></div>');

    var foot = '<button class="btn ghost" id="drawer-cancel">取消</button>' +
      (isNew ? '' : '<button class="btn danger" id="drawer-del-item">删除条目</button>') +
      '<button class="btn accent" id="drawer-save-item">保存</button>';

    openDrawer(isNew ? ("新建条目 · " + group.name) : "编辑条目", html, foot);

    var sw = $("f-enabled");
    sw.addEventListener("click", function () {
      sw.setAttribute("aria-checked", sw.getAttribute("aria-checked") === "true" ? "false" : "true");
    });
    $("drawer-cancel").addEventListener("click", closeDrawer);

    if (!isNew) {
      $("drawer-del-item").addEventListener("click", function () {
        window.Api.deleteItem(group.id, it.id).then(function (file) {
          applyGroups(file);
          closeDrawer();
          toast("条目已删除", "ok");
        }).catch(function (e) { toast("删除失败：" + e, "err"); });
      });
    }

    $("drawer-save-item").addEventListener("click", function () {
      var label = $("f-label").value.trim();
      var content = $("f-content").value;
      if (!label) { toast("请填写名称", "err"); return; }
      if (!content.trim()) { toast("请填写内容", "err"); return; }

      var payload = {
        id: it.id || uid("itm"),
        label: label,
        content: content,
        remark: $("f-remark").value.trim() || null,
        enabled: sw.getAttribute("aria-checked") === "true",
        order: parseInt($("f-order").value, 10) || 0,
        hotkey_hint: $("f-hint").value.trim() || null,
        completion: !!it.completion,
        created_at: it.created_at || nowIso(),
        updated_at: nowIso(),
        stats: it.stats
      };
      window.Api.upsertItem(group.id, payload).then(function (file) {
        applyGroups(file);
        closeDrawer();
        toast("条目已保存", "ok");
      }).catch(function (e) { toast("保存失败：" + e, "err"); });
    });
  }

  /* ---------- events ---------- */

  function setView(v) {
    App.view = v;
    ["items", "settings", "io", "diag"].forEach(function (n) {
      $("pane-" + n).hidden = (n !== v);
    });
    Array.prototype.forEach.call(document.querySelectorAll(".nav-btn"), function (b) {
      b.classList.toggle("is-on", b.getAttribute("data-nav") === v);
    });
    var titles = { items: "条目", settings: "设置", io: "导入导出", diag: "诊断" };
    if (v !== "items") {
      $("view-title").textContent = titles[v];
      $("view-desc").textContent = v === "settings" ? "调整触发、注入与外观行为"
        : v === "io" ? "批量导入与备份导出" : "运行状态与调试工具";
    } else {
      renderItems();
    }
    $("btn-add-item").style.display = (v === "items") ? "" : "none";
    if (window.Panels && window.Panels.onView) { window.Panels.onView(v); }
  }

  function bind() {
    $("btn-add-group").addEventListener("click", function () { groupDrawer(null); });
    $("btn-add-item").addEventListener("click", function () {
      var g = currentGroup();
      if (!g) { toast("请先新建一个分组", "err"); return; }
      itemDrawer(g, null);
    });
    $("drawer-close").addEventListener("click", closeDrawer);
    $("drawer-mask").addEventListener("click", closeDrawer);
    document.addEventListener("keydown", function (e) {
      if (e.key === "Escape" && !$("drawer").hidden) { closeDrawer(); }
    });

    $("group-search").addEventListener("input", function () {
      App.groupSearch = this.value;
      renderGroupList();
    });
    $("item-search").addEventListener("input", function () {
      App.itemSearch = this.value;
      renderItems();
    });

    $("group-list").addEventListener("click", function (e) {
      var row = e.target.closest(".group-row");
      if (!row) { return; }
      App.currentGroupId = row.getAttribute("data-gid");
      renderGroupList();
      if (App.view !== "items") { setView("items"); } else { renderItems(); }
    });

    $("group-list").addEventListener("dblclick", function (e) {
      var row = e.target.closest(".group-row");
      if (!row) { return; }
      var g = App.groups.filter(function (x) { return x.id === row.getAttribute("data-gid"); })[0];
      if (g) { groupDrawer(g); }
    });

    $("item-list").addEventListener("click", function (e) {
      var card = e.target.closest(".item-card");
      if (!card) { return; }
      var g = currentGroup();
      if (!g) { return; }
      var iid = card.getAttribute("data-iid");
      var it = (g.items || []).filter(function (x) { return x.id === iid; })[0];
      if (!it) { return; }

      var act = e.target.getAttribute("data-act");
      if (act === "toggle") {
        e.stopPropagation();
        var next = Object.assign({}, it, { enabled: !it.enabled, updated_at: nowIso() });
        window.Api.upsertItem(g.id, next).then(function (file) {
          applyGroups(file);
        }).catch(function (err) { toast("操作失败：" + err, "err"); });
        return;
      }
      if (act === "del") {
        e.stopPropagation();
        window.Api.deleteItem(g.id, it.id).then(function (file) {
          applyGroups(file);
          toast("条目已删除", "ok");
        }).catch(function (err) { toast("删除失败：" + err, "err"); });
        return;
      }
      itemDrawer(g, it);
    });

    Array.prototype.forEach.call(document.querySelectorAll(".nav-btn"), function (b) {
      b.addEventListener("click", function () { setView(b.getAttribute("data-nav")); });
    });

    Array.prototype.forEach.call(document.querySelectorAll("#item-filters .chip"), function (c) {
      c.addEventListener("click", function () {
        Array.prototype.forEach.call(document.querySelectorAll("#item-filters .chip"), function (x) {
          x.classList.remove("is-on");
        });
        c.classList.add("is-on");
        App.itemFilter = c.getAttribute("data-filter");
        renderItems();
      });
    });

    $("btn-toggle-hook").addEventListener("click", function () {
      var btn = this;
      btn.disabled = true;
      var p = App.hook.running ? window.Api.stopHook() : window.Api.startHook();
      p.then(function () {
        return refreshHook();
      }).then(function () {
        toast(App.hook.running ? "钩子已启动" : "钩子已停止", "ok");
      }).catch(function (e) {
        toast("操作失败：" + e, "err");
      }).then(function () { btn.disabled = false; });
    });
  }

  function boot() {
    bind();
    setView("items");
    loadAll().then(function () {
      if (window.Panels && window.Panels.init) { window.Panels.init(); }
      setView("items");
    });
    setInterval(refreshHook, 2000);
  }

  App.renderItems = renderItems;
  App.renderGroupList = renderGroupList;
  App.refreshHook = refreshHook;
  App.currentGroup = currentGroup;
  App.toast = toast;
  App.applyGroups = applyGroups;
  App.setView = setView;
  window.App = App;

  window.addEventListener("DOMContentLoaded", boot);
})();
