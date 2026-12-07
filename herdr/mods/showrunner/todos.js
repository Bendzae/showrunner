// The person's todo list, under the tree: what agents of any session need
// them to do (`showrunner user-todo`), in the order to do them. A click opens
// a todo: its details, a note, done / won't do (the agent that asked is told)
// and the way to the session that asked.

import { div } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, TextView } from "gpui-base";
import { theme, run, notify, layout } from "herdr";
import { sr, clean, liveSessions, show } from "./lib.js";

export const TODOS_BLOCK = "todos";

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

export const todosHidden = () => Boolean(find(layout(), TODOS_BLOCK)?.hidden);

export function toggleTodos() {
  run(todosHidden() ? "layout.show" : "layout.hide", { id: TODOS_BLOCK });
}

function dueLabel(due) {
  if (!due) return null;
  const left = due - Date.now() / 1000;
  if (left <= 0) return ["overdue", true];
  if (left < 3600) return [`due in ${Math.ceil(left / 60)}m`, true];
  if (left < 86400) return [`due in ${Math.round(left / 3600)}h`, true];
  const at = new Date(due * 1000);
  return [`due ${at.toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" })}`, false];
}

const priorityColor = (t, p) => [t.blocked, t.ansi3, t.muted, t.dim][p] ?? t.dim;

// "project/task/session" → "task/session", "task" for a main session.
function shortRef(ref) {
  const [, task, session] = (ref ?? "").split("/");
  if (!task) return ref ?? "";
  return session === "main" ? task : `${task}/${session}`;
}

export class Todos {
  init(cx) {
    this.todos = [];
    this.error = null;
    this.open = null;
    this.note = InputState.new({ placeholder: "A note for the agent (optional)…" });
    this.note.on("submit", (_e, cx) => this.addNote(cx));
    this.load(cx);
    cx.timer.every(3000, (cx) => this.load(cx));
  }

  load(cx) {
    if (this.loading) return;
    this.loading = true;
    cx.spawn(async (cx) => {
      const r = await sr(["user-todo", "list", "--json"]);
      this.loading = false;
      if (r.code === 0) {
        try { this.todos = JSON.parse(r.stdout); this.error = null; } catch (e) { this.error = String(e); }
      } else {
        this.error = clean(r.stderr) || "showrunner did not answer";
      }
      cx.notify();
    });
  }

  change(cx, args, done) {
    cx.spawn(async (cx) => {
      const r = await sr(["user-todo", ...args]);
      if (r.code !== 0) notify({ title: "The todo didn't change", body: clean(r.stderr), level: "error" });
      else done?.();
      this.load(cx);
    });
  }

  toggle(cx, id) {
    this.open = this.open === id ? null : id;
    this.note.set_value("");
    cx.notify();
  }

  close(cx, todo, how) {
    const note = this.note.value().trim();
    this.change(cx, [how, todo.id, ...(note ? ["--note", note] : [])], () => { this.open = null; this.note.set_value(""); });
  }

  addNote(cx) {
    const note = this.note.value().trim();
    if (!note || !this.open) return;
    this.change(cx, ["note", this.open, note], () => this.note.set_value(""));
  }

  // The session that asked: its terminal when it runs, else its row in the tree.
  jump(todo) {
    const cm = todo.created_by;
    if (!cm) return notify({ title: "No session asked for this one", level: "info", timeout: 3000 });
    const live = liveSessions()[cm];
    if (live) show(cm.split("__").slice(0, 3).join("__"), cm, live.address, true);
    else run(`showrunner.select:s:${cm}`);
  }

  render() {
    const t = theme();
    const number = new Map(this.todos.map((x, i) => [x.id, i + 1]));
    const small = (id, label, onClick, color) => div().id(id).px(6).h(22).flex().flex_none().items_center().rounded(5).text_size(11.5)
      .text_color(color ?? t.dim).cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground))
      .on_click((_e, cx) => { cx.stop_propagation(); onClick(cx); }).child(label);
    const rows = this.todos.map((todo, i) => {
      const blocked = todo.blocked_by.length > 0;
      const due = dueLabel(todo.due);
      const facts = [
        ...(due ? [div().text_color(due[1] ? t.blocked : t.dim).child(due[0])] : []),
        ...(blocked ? [div().child(`waiting on ${todo.blocked_by.map((d) => `#${number.get(d) ?? d}`).join(", ")}`)] : []),
        ...(todo.created_by_ref ? [div().truncate().child(shortRef(todo.created_by_ref))] : []),
      ];
      const opened = this.open === todo.id;
      const row = v_flex().id(`todo-${todo.id}`).px(8).py(5).gap(2).rounded(7).cursor_pointer()
        .bg(opened ? t.selected : t.chrome).hover((s) => s.bg(opened ? t.selected : t.hover)).when(blocked && !opened, (el) => el.opacity(0.55))
        .on_click((_e, cx) => this.toggle(cx, todo.id))
        .child(h_flex().gap(7).items_start()
          .child(div().mt(5).size(7).flex_none().rounded(4).bg(priorityColor(t, todo.priority)))
          .child(div().flex_1().min_w(0).text_size(12.5).text_color(t.foreground).when(!opened, (el) => el.truncate()).child(`${i + 1}. ${todo.title}`))
          .child(small(`todo-jump-${todo.id}`, "↗", () => this.jump(todo))))
        .when(facts.length > 0, (el) => el.child(h_flex().pl(14).gap(8).min_w(0).text_size(11).text_color(t.dim).children(facts)));
      if (!opened) return row;
      return row
        .when(Boolean(todo.details), (el) => el.child(div().pl(14).pt(4).text_size(12).text_color(t.muted).child(TextView.markdown(`todo-details-${todo.id}`, todo.details))))
        .children((todo.notes ?? []).map((n, k) => div().pl(14).text_size(11.5).text_color(t.muted).child(`✎ ${n}`).id(`todo-note-${todo.id}-${k}`)))
        .child(div().id(`todo-input-${todo.id}`).ml(14).mt(4).h(28).px(8).flex().items_center().rounded(6).border_1().border_color(t.border)
          .cursor_text().on_click((_e, cx) => cx.stop_propagation())
          .child(Input.new(this.note).h_full().text_size(12).text_color(t.foreground)))
        .child(h_flex().pl(10).pt(2).gap(2)
          .child(small(`todo-done-${todo.id}`, "✓ Done", (cx) => this.close(cx, todo, "done"), t.done))
          .child(small(`todo-wontdo-${todo.id}`, "✕ Won't do", (cx) => this.close(cx, todo, "wontdo")))
          .child(small(`todo-addnote-${todo.id}`, "Add note", (cx) => this.addNote(cx)))
          .child(div().flex_1())
          .child(small(`todo-session-${todo.id}`, "Go to session ↗", () => this.jump(todo))));
    });
    const empty = this.error ?? (this.todos.length ? null : "Nothing needs you right now.");
    return v_flex().id("todos").size_full().min_h(0).bg(t.chrome).border_t(1).border_color(t.border).text_color(t.foreground)
      .child(h_flex().h(30).flex_none().px(12).gap(6).items_center()
        .child(div().text_size(11).font_semibold().text_color(t.dim).child("FOR YOU"))
        .when(this.todos.length > 0, (el) => el.child(div().px(5).rounded(4).bg(t.raised).text_size(10.5).text_color(t.muted).child(String(this.todos.length))))
        .child(div().flex_1())
        .child(small("todos-hide", "Hide", () => toggleTodos())))
      .child(v_flex().id("todos-body").flex_1().min_h(0).overflow_y_scrollbar().px(4).pb(6).gap(1)
        .when(Boolean(empty), (el) => el.child(div().px(8).py(4).text_size(12).text_color(t.dim).child(empty)))
        .children(rows));
  }
}
