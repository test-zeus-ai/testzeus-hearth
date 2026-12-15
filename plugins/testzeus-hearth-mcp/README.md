# TestZeus Hearth MCP server

This Claude Code plugin registers the Hearth MCP server, `hearth mcp`, and installs the
`testzeus-hearth` skills with it. With it, Claude can check the farm, open Chrome, Firefox,
Android emulators and iOS simulators on it, drive them, take screenshots, and find past sessions
and their videos.

Install the `hearth` CLI first: see the
[install guide](https://test-zeus-ai.github.io/testzeus-hearth/guide/install/).

```text
/plugin install testzeus-hearth-mcp --marketplace test-zeus-ai/testzeus-hearth
```

It asks for two settings, which `/plugin configure testzeus-hearth-mcp@testzeus-hearth` changes
later:

| Setting | Default | What |
| --- | --- | --- |
| Farm URL | `http://localhost:8080` | Passed to the server as `HEARTH_URL` |
| API key | empty | Passed as `HEARTH_KEY` and kept in Claude Code's credential store. Leave it empty for a local farm from `hearth up`: the server reads the key from the cluster |

The server talks only to the farm and sends nothing anywhere else. Its 28 tools, and what each can
change, are listed in [Coding agents](https://test-zeus-ai.github.io/testzeus-hearth/guide/coding-agents/).

Apache-2.0.
