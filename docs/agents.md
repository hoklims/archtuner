# Connecting a coding agent

[README](../README.md) · [Français](fr/agents.md)

```sh
archtuner mcp-config . --client codex
archtuner mcp-config . --client vscode
archtuner mcp-config . --client cursor
archtuner mcp-config . --client claude
```

Merge the printed entry into your client's MCP configuration. For [Codex](https://developers.openai.com/codex/mcp/), use the TOML block in your Codex config. Other clients receive JSON. The snippet pins the current executable and absolute project root, includes existing project settings and leaves the test runner disabled. Review paths locally and avoid committing machine-specific entries. One server serves one root. Restart after changing settings.

## Checking a change before you read it

`arch_diff` tells the agent whether its work in progress closes a dependency cycle or breaks a rule of the project, such as [a link that you forbid](checks.md#keeping-two-parts-apart), files that are not committed yet included. Add this to your project rules:

> Before you hand over a change, call arch_diff with the commit or the branch where the work started. On `regression`, correct the link that it names, then ask again. `indeterminate` is a doubt and not an approval: read its reasons and report them.

The answer has a `status`, a `summary`, the path of each new cycle with files and lines, the broken rules with the link and your reason, and the reasons of each doubt. It reads the whole Git repository, writes nothing in it and runs no project code. You get the same answer with

```sh
archtuner pr --base main --worktree
```

With `HEAD` as the base, only the changes that are not committed count. When Git does not record the settings in `.archtuner`, a change to them leaves no trace, so `arch_diff` refuses to answer until a person restarts the server. [What each status means](comparing.md)

Nothing forces an agent to call it. Keep [the check in CI](../README.md#review-pull-requests-in-ci) for that.

## Following a plan

The underlying command is `archtuner mcp --stdio --root .`. To produce events continuously, run `archtuner watch --root . --interval 60` separately with matching settings. The local SQLite journal defaults to a per-root directory under LOCALAPPDATA, XDG_STATE_HOME or ~/.local/state. Set `--state DIR` outside the source and candidate for an explicit location.

To work through a plan, an agent can use this instruction in its project rules.

> At the start of a task, read arch_events from the last saved cursor. Use arch_analyze, arch_job and arch_optimize to refresh the plan if necessary. Read the supporting evidence with arch_read. Treat incomplete evidence and compliance.review as requests for review. Only claim eligible work in a host-approved isolated candidate. Verify the candidate and record the result before finishing.

The [ten MCP tools](contrats/tools-list.json) also support claim renewal, verification and completion. Clients can subscribe to `arch://local/signals` or poll the journal. **The server does not wake a dormant agent or edit code.** A client must consume the event, apply the change and run the checks. [Protocol details](../crates/protocol/README.md).

Keep the runner disabled on untrusted code. Enabling `--runner rustc` or `--runner cargo` and `--candidate DIR` authorizes executing project code. Use a separate trusted environment. The candidate must be outside the original source. Isolation by directory is not an OS sandbox. The default policy is advisory.
