# TestZeus Hearth skills

Hearth is an open-source browser and device farm for Kubernetes. One URL serves Playwright, CDP,
Selenium and Appium, with real Chrome, Firefox and WebKit, Android emulators and iOS simulators,
and a video of every session. This plugin teaches Claude to set it up and use it.

## Skills

| Skill | What Claude does with it |
| --- | --- |
| `hearth-setup` | Installs the `hearth` CLI, brings up a farm (local kind cluster, AWS, GCP or an existing cluster) and checks it with `hearth status` and `hearth doctor` |
| `hearth-connect-tests` | Points an existing Playwright, Selenium or Appium suite at the farm, matches the Playwright version, and sets up CI |
| `hearth-debug-session` | Finds a failed or stuck session, downloads its video and device log with `hearth artifacts`, and maps the error to a fix |
| `hearth-devices` | Adds Macs for iOS simulators, chooses their devices, uploads apps and sets Appium capabilities |

## What it runs

The plugin holds only skills: no hooks, scripts or servers. The skills ask Claude to run the
`hearth` CLI and, with your consent, `kubectl`, `helm`, `docker` and `kind`. They never ask you to
paste an API key into the chat: `hearth` reads the key from your cluster or from `HEARTH_KEY` in
your own terminal. Commands that create cloud resources (`hearth up aws`, `hearth up gcp`) or
change shared hosts need your explicit yes.

Install the plugin in Claude Code with:

```text
/plugin install testzeus-hearth --marketplace test-zeus-ai/testzeus-hearth
```

Install the CLI from the [install guide](https://test-zeus-ai.github.io/testzeus-hearth/guide/install/).
To let Claude Code read sessions and drive browsers on the farm directly, also install the
`testzeus-hearth-mcp` plugin from the `test-zeus-ai/testzeus-hearth` marketplace.

## Privacy

The skills send nothing anywhere. A Hearth farm sends usage telemetry to TestZeus by default
(errors, session timing and an hourly farm snapshot; never keys, team names, page URLs or
artifacts), and one setting turns it off: see
[Telemetry](https://test-zeus-ai.github.io/testzeus-hearth/guide/telemetry/). TestZeus's privacy
policy: https://testzeus.com/privacy.

## Support

Questions and bugs: https://github.com/test-zeus-ai/testzeus-hearth/issues. Docs:
https://test-zeus-ai.github.io/testzeus-hearth/.

## License

Apache-2.0.
