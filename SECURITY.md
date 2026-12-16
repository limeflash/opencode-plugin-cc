# Security policy

## Reporting a vulnerability

Please report security problems privately through
[GitHub security advisories](https://github.com/limeflash/opencode-plugin-cc/security/advisories/new),
not in a public issue. Include what you ran, what happened, and the plugin and opencode versions.

You can expect an acknowledgement within a few days. Fixes ship in a patch release and are credited
in the changelog unless you prefer otherwise.

## Scope

In scope: anything that lets a run do more than its profile allows (a read-only run that writes or runs
commands, a write run that escapes the repository), secrets reaching a model despite redaction, the
release download or checksum check, and state corruption.

Out of scope: vulnerabilities in opencode itself or in model providers; report those to
[opencode](https://github.com/anomalyco/opencode). The plugin has no OS sandbox; its guarantees are those
of opencode's permission system, as described in the README's security model.
