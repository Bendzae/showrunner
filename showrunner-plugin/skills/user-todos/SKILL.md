---
name: user-todos
description: The person's todo list, shared by every session and shown in the Herdr app's sidebar. Use it when you need the person to do something you can't do yourself (approve, decide, log in, review, run a prod command, reply to someone), when you are blocked on them, when they ask what needs them, or when a message starting with [user-todo <id>] tells you they closed or noted one of your todos.
---

The person keeps one todo list for everything agents need from them, across all projects and
sessions. It sits under the tree in the Herdr app, in the order to do things. They mark todos
done or won't do there, and can leave a note. You reach the same list through the `showrunner`
CLI:

```sh
showrunner user-todo list                       # open todos, in order, with ids and who asked
showrunner user-todo show <id>                  # one todo, closed ones too, with the person's notes
showrunner user-todo add "<title>" [--details "<what, why, how>"] [--priority p0..p3]
                         [--due <when>] [--depends-on <id>,<id>] [--rank <n>]
showrunner user-todo update <id> [--title ..] [--details ..] [--priority ..] [--due ..|--no-due]
                         [--depends-on <ids>] [--rank <n>|--no-rank]
showrunner user-todo done|wontdo <id> [--note "<text>"]
showrunner user-todo note <id> "<text>"  |  reopen <id>
```

`--due` takes `2026-12-08` (the end of that day), `'2026-12-08 14:00'`, RFC 3339, or `+30m`,
`+2h`, `+1d`.

**When to add one.** Only for things the person has to do themselves: a decision, an approval,
a login or secret, a review, a reply to someone, a command they run (prod), something to try on
their device. Don't add work you can do yourself, and don't add a todo for a question you can
just ask them in this conversation while they are watching it. Run `list` first: when a
todo for the same thing exists, update it instead of adding another.

**Writing one.** The title is the action, short, starting with a verb ("Approve the staging
DB migration"). Put what it is for, where to do it and anything they need (links, the exact
command) in `--details`, so they can act without opening this session. Your session is recorded
as the one that asked; the person can jump to it from the todo.

**Order.** The list sorts itself: todos ranked by an agent first, then overdue and due within
a day, then by priority (p0 drop everything, p1 today, p2 soon, the default, p3 whenever),
then the oldest. A todo never comes before one it depends on; those still waiting on another
come last. Set priority and due honestly. Use `--rank` only when the computed order is clearly
wrong (lower ranks go first); remove it with `--no-rank` once it no longer applies. Every agent
may edit any todo: fix priorities, due times and dependencies across the list when you know
better, and close todos that no longer apply with `wontdo` and a note why.

**When the person acts.** A message `[user-todo <id>] The person marked as done …` (or won't
do, added a note to, reopened) comes to the session that asked, with their note if they left
one. Carry on with what you were waiting for, or adjust. When what you needed changes, update
the todo; when you no longer need it, close it yourself.
