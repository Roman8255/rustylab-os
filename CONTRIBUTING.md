# Contributing

Fork the repository, make your change on a branch and open a pull request. Nobody pushes to `main`
directly; the maintainer reviews and merges.

Before you send it:

```sh
scripts/test.sh
```

- One change per pull request, with a test for new behaviour.
- The rules for UI text, translations and security are in `CLAUDE.md`, under "Rules for changes".
- Sample data only: no real names, addresses or brands.
- CI must be green (tests, lint, dependency, secret and antivirus checks).

Security problems go privately, see `SECURITY.md`. Contributions are released under the MIT license.
