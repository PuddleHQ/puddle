# Security policy

Puddle runs development containers in microVMs and decides what network traffic may leave them, so
security problems matter here even before a first release.

## Reporting a vulnerability

Please report security problems privately, by email to <puddle-security@tijsvankampen.be>, not in a
public issue or pull request. Include what you found, how to reproduce it, and the version or commit
you tested.

You can also use GitHub's private vulnerability reporting (the repository's Security tab, "Report a
vulnerability").

We aim to answer within a week. Once a fix is ready, we agree with you when and how the problem is
made public, and credit you if you want.

## Supported versions

Only the latest release on `main` and the current `develop` are looked at. Puddle 0.1 is a beta, so
expect fixes to ship as a new release, not as a patch to an older one.
