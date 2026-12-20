# hearth-mcp

An [MCP](https://modelcontextprotocol.io) server that lets coding agents (Claude Code, Codex,
Cursor, VS Code with Copilot, Gemini CLI, ...) use a Hearth farm: check it, open a real browser
or device on it, drive it, look at screenshots, and find sessions and their recordings.

`hearth mcp` runs it over stdio. It reads two environment variables:

| Variable | What |
| --- | --- |
| `HEARTH_URL` | The farm URL, for example `http://localhost:8080` |
| `HEARTH_KEY` | Your team's API key (`hearth key`, or the `hearth-key-<team>` secret) |

The key is sent only as `Authorization: Bearer` to the farm. It is never logged, never part of a
tool answer, and `connection_info` snippets read it from `HEARTH_KEY` instead of printing it.

## Register it with your agent

Keep the key out of committed files: let the agent inherit `HEARTH_KEY` from your shell, or put
it in a user-level (not project-level) config.

**Claude Code**

```bash
claude mcp add hearth --env HEARTH_URL=http://localhost:8080 --env HEARTH_KEY="$HEARTH_KEY" -- hearth mcp
```

With both variables already exported in the shell that starts Claude Code,
`claude mcp add hearth -- hearth mcp` is enough.

**Codex** (`~/.codex/config.toml`)

```toml
[mcp_servers.hearth]
command = "hearth"
args = ["mcp"]
env_vars = ["HEARTH_URL", "HEARTH_KEY"]
```

**Cursor** (`~/.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "hearth": {
      "command": "hearth",
      "args": ["mcp"],
      "env": { "HEARTH_URL": "http://localhost:8080", "HEARTH_KEY": "${env:HEARTH_KEY}" }
    }
  }
}
```

**VS Code with Copilot** (`.vscode/mcp.json`; the key is asked for once and stored by VS Code)

```json
{
  "inputs": [
    { "type": "promptString", "id": "hearth-key", "description": "Hearth API key", "password": true }
  ],
  "servers": {
    "hearth": {
      "type": "stdio",
      "command": "hearth",
      "args": ["mcp"],
      "env": { "HEARTH_URL": "http://localhost:8080", "HEARTH_KEY": "${input:hearth-key}" }
    }
  }
}
```

**Gemini CLI** (`~/.gemini/settings.json`)

```json
{
  "mcpServers": {
    "hearth": {
      "command": "hearth",
      "args": ["mcp"],
      "env": { "HEARTH_URL": "http://localhost:8080", "HEARTH_KEY": "$HEARTH_KEY" }
    }
  }
}
```

## Tools

Session ids are optional on the browser and device tools: they default to the latest session
this server opened. Text answers are cut at 20 kB and say so. Farm errors come back as tool
errors with the farm's own message, for example
`no element matches #missing (HTTP 404, no such element)`.

### The farm

| Tool | Arguments | Answers |
| --- | --- | --- |
| `farm_status` | | Team, running sessions, limit, and every pool with ready, busy and queued counts |
| `list_sessions` | `state?` (`queued`, `running`, `finishing`, `done`, `failed`), `limit?` (1-500, default 20) | The team's sessions, newest first |
| `get_session` | `session_id` | One session, its web UI page and artifact URLs |
| `stop_session` | `session_id` | Stops a running session of any protocol |
| `session_screenshot` | `session_id` | The current screen of any running session, as a JPEG image |
| `connection_info` | `framework` (`playwright`, `selenium`, `appium`), `language?` (`js`, `python`, `java`, `dotnet`), `engine?` | Endpoints and a snippet to connect a test suite |
| `upload_app` | `path` | Uploads a local `.apk` or simulator `.app.zip`; answers its `hearth:app:` ref |

### Browsers (W3C WebDriver, the farm's Selenium pools)

| Tool | Arguments | Answers |
| --- | --- | --- |
| `browser_open` | `engine?` (`chrome`, `firefox`), `url?`, `pool?` | Session id, title, URL, live view link and a screenshot |
| `browser_navigate` | `url`, `session_id?` | Title and URL |
| `browser_click` | `selector` (CSS), `session_id?` | Title and URL after the click |
| `browser_type` | `selector`, `text`, `clear?`, `press_enter?`, `session_id?` | Confirmation |
| `browser_text` | `selector?`, `session_id?` | Visible text of the element or the page |
| `browser_screenshot` | `selector?`, `session_id?` | PNG of the viewport or one element |
| `browser_eval` | `script` (function body, use `return`), `args?`, `session_id?` | The result as JSON |
| `browser_close` | `session_id?` | Ends the session; the recording stays |

### Devices (Appium W3C)

| Tool | Arguments | Answers |
| --- | --- | --- |
| `device_open` | `platform` (`android`, `ios`), `pool?`, `app?` (`hearth:app:...`) | Session id, live view link and a screenshot |
| `device_tap` | `x`, `y` (points), `session_id?` | Confirmation |
| `device_type` | `text`, `session_id?` | Types into the focused field |
| `device_screenshot` | `session_id?` | PNG of the screen |
| `device_source` | `session_id?` | The UI hierarchy as XML |
| `device_close` | `session_id?` | Ends the session; the device is reset for the next user |

### Hosts (admin keys)

| Tool | Arguments | Answers |
| --- | --- | --- |
| `hosts_list` | | Every device host: status, device plan, busy devices, capacity, reachability |
| `host_show` | `name` | One host in full: machine facts, installed runtimes and AVDs, plan, devices |
| `host_add` | `name`, `like?` | The one-time join command to run on the new Mac (works once, expires in an hour) |
| `host_set_plan` | `name`, `devices` | Replaces the host's device plan |
| `host_drain` | `name` | No new sessions; running ones finish |
| `host_resume` | `name` | The host takes sessions again |
| `host_remove` | `name`, `confirm` | Revokes the host's token and stops its sessions; needs `confirm: true` |

Every tool has a title and MCP hints: read-only tools say so, and tools that act on a page, an
app or the farm say whether they can destroy something. `browser_eval` runs any script in the
page, `upload_app` reads a local `.apk` or `.zip` and sends it to the farm, and `host_add` returns
a join secret: agents should show it to you and not store it.

When the agent disconnects, the server ends any browser or device session it opened and did
not close, so forgotten sessions do not hold a slot until the farm's idle timeout.

## Without a key

`hearth mcp` starts even with no key, so a client or a directory can list its tools. Every tool
call then answers with what to set. The server sends nothing anywhere but the farm.

## Using the crate

```rust
let config = hearth_mcp::Config::new(&url, &key)?;
hearth_mcp::serve_stdio(config).await?;
```

`serve(config, reader, writer)` does the same on any pair of byte streams. The server writes
only protocol messages to its output; send logs to stderr.

## Tests

```bash
cargo test -p hearth-mcp                      # unit tests and the protocol against a fake farm
HEARTH_URL=http://localhost:8080 HEARTH_KEY=... \
  cargo test -p hearth-mcp --test live -- --ignored   # drives a real Chrome on a farm
```
