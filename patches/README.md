# Patches

`git format-patch` output for this repository, so the work can be moved or
reviewed without a remote.

```sh
git apply --check patches/*.patch    # from an empty tree that shares our root
git am patches/*.patch               # same, but records the commits
```

| File | Contents |
|---|---|
| `0001-…` | Package, typed `Idevice` module, spike, Windows build and headers |
| `0002-…` | Artifact-bundle variants named after the Swift triple |
| `0003-…` | SwiftLint config and Makefile matching xtool |

Notes:

- `0001` is large because it commits `include/idevice.h`, the generated ABI
  header (about 400 KB). It is kept under version control on purpose: it is the
  contract this package exposes, and it is patched for Windows (see
  `scripts/build.sh`). The rest of `out/` is git-ignored.
- The series stops at `4c46854`; the documentation commit that follows it is not
  included by construction. Regenerate after any new commit:

  ```sh
  git format-patch --root -o patches HEAD
  ```

- For a byte-exact transfer of the whole history (branches included), a bundle is
  simpler than patches:

  ```sh
  git bundle create swift-idevice.bundle --all
  git clone swift-idevice.bundle swift-idevice
  ```
