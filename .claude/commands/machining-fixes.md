---
description: "Use when the user gives a list of fixes or small changes to the Machining workspace to make in one go."
argument-hint: "<the list> [quick]"
---
Make every item on this list:

$ARGUMENTS

1. Read `docs/machining-notes.md`. Search `docs/machining-history.md` only for the reason behind
   something you are about to change.
2. Make all the changes before building; don't stop between items. Where an item could mean two
   things, take the likelier one and say which. Ask only if the wrong guess would cost real work.
3. Keep to the fork's rules: new words in English only, in `assets/locales/pending/machining.json`;
   no unwrap, expect or panic outside tests; upstream files touched as little as possible; no
   wording, icons or code from other CAM programs.
4. A change to where the cutter goes needs a test in `feature-machining` that fails without it.
5. Check it as `.claude/commands/machining-check.md` says, once for the whole list. If the list says
   `quick`, use its quick form.
6. Update the notes if a rule or a file's place changed, and add the decision to the history.
7. Commit, `git fetch origin arlen`, and push with `git push origin HEAD:arlen`. Never force. If the
   branch has commits you lack, merge them first.

Reply with the items by number: done, or why not. Then the check table, and that they can pull with
`arlen-pull-and-run.cmd`.
