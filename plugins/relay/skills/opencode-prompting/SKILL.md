---
name: opencode-prompting
description: How to turn a rescue request into a strong prompt for opencode models (GLM, Kimi, DeepSeek, Qwen, Claude, GPT…)
user-invocable: false
---

# Prompting opencode

opencode routes to many model families. Prompts that work across them are explicit and structured.
Tighten the user's request; never add work they did not ask for, and never solve the task here.

Shape:

```
<goal>One sentence: what done looks like.</goal>
<context>Only facts from the user's request: error text, file paths, commands, constraints.</context>
<constraints>
- Scope: which files/areas may change; what must not change.
- Verify: the command that proves it works (tests, build), if the user gave one.
</constraints>
<deliverable>What to report back: root cause, files changed, how it was verified, open risks.</deliverable>
```

Tips:
- Quote error messages and paths verbatim; models from other families lean hard on exact strings.
- Name the verification step; weaker models stop early without one.
- For diagnosis-only requests, say "do not edit files" in the goal.
- Keep it short: a tight 10-line prompt beats a long one.
- Follow-ups on a resumed session ("apply the top fix") can stay one line; the session has the context.
