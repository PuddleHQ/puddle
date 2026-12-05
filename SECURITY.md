# Security policy

Puddle runs each workspace in its own microVM and decides what network traffic may leave it, so a
security bug in Puddle can expose the machine and the accounts it guards.

## Reporting a vulnerability

Report security problems privately, by email to <puddle-security@tijsvankampen.be>, not in a public
issue or pull request. Include what you found, how to reproduce it, and the version or commit you
tested.

You can also use GitHub's private vulnerability reporting: the repository's Security tab, "Report a
vulnerability".

We aim to answer within a week. Once a fix is ready, we agree with you when and how to make the
problem public, and we credit you if you want.

## Supported versions

We fix only the latest release on `main` and the current `develop`. Puddle 0.1 is a beta, so a fix
ships as a new release, not as a patch to an older one.
