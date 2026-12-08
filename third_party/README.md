# third_party/idevice

A checkout of [`jkcoxson/idevice`](https://github.com/jkcoxson/idevice), pinned to
tag `v0.1.68`.

```sh
git clone --depth 1 --branch v0.1.68 https://github.com/jkcoxson/idevice.git third_party/idevice
```

The pin is exact on purpose: `idevice` changes its Rust API and its C header on
point releases, so "any 0.1.x" is not a thing. When bumping:

1. Check out the new tag, run `scripts/build.sh` for every target, and fix
   anything that broke.
2. Diff `ffi/idevice.h` — new enumerators may collide with the Windows SDK the
   same way `Unknown` does.
3. Update the version in `scripts/build.sh`, `out/…/info.json` and this file.

The crate is consumed through its C FFI only. No Rust code here is modified, and
all iOS logic stays upstream.
