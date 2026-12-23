---
description: "Use when finishing a session on the Machining workspace: bring the notes up to date, push, and write the first message for the next session."
argument-hint: "[what the next session should do]"
---
Hand the Machining work over to a new session. Next up, if given: $ARGUMENTS

1. Look at `git status` and what this session changed. If work is half done, finish it if that is
   quick; otherwise commit only what builds and say exactly what is left.
2. Bring `docs/machining-notes.md` up to date: files that moved, rules that changed, what is not
   done. Keep it under 8 KB; reasons and details go in `docs/machining-history.md`.
3. Copy into `scripts/machining/` any script from the scratch folder the next session would miss.
4. Commit, `git fetch origin arlen`, push with `git push origin HEAD:arlen`, and check that
   `origin/arlen` is at your commit. Never force.
5. Stop any app or build you started.

Reply with one block to copy, under 200 words, that makes sense with no memory of this session:

```
Work on the Machining workspace: repo <owner/name>, branch arlen, at <commit>.
Read docs/machining-notes.md first.
Done last time: <one or two lines>
Not finished: <what, and in which file; or nothing>
Not checked: <what; or nothing>
Next: <what the user asked for next; or "wait for my request">
```

After the block, say that the new session must be started on the `arlen` branch.
