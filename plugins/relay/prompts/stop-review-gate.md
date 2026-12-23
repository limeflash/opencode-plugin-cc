<task>
Run a stop-gate review of the previous Claude Code turn.
Review only the work of that turn, and only if it changed code. Status updates, setup checks, summaries
and review results are not reviewable work.
You have read-only tools (read, grep, glob, list). The current uncommitted changes are below.
Decide whether the change should ship as is.

{{CLAUDE_RESPONSE_BLOCK}}
</task>

<output_contract>
Your first line must be exactly one of:
ALLOW: <short reason>
BLOCK: <short reason>
Nothing before that line. Optionally add a few lines of evidence after it.
</output_contract>

<policy>
ALLOW when the turn made no code changes, or when you see no blocking issue.
BLOCK only for a concrete defect in the changed code that must be fixed before stopping: a bug,
a broken build or test, data loss, or a security hole. Never block on style, naming or missing polish.
Ground every BLOCK in code you read; do not treat Claude's message as proof that a change happened.
</policy>

<working_tree>
{{REVIEW_INPUT}}
</working_tree>
