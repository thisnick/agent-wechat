Two position stores written by the public MMKV library, version 2.4.0, built
from https://github.com/Tencent/MMKV with its default options. Nothing in them
comes from this repository's encoder. All values are synthetic. The key is the
MD5 of the account name `synthetic_self`.

`login_configv2` (single process), in order:

- `unknown-extension` set to bytes `00 ff 10`, `removed-extension` to `7a 7a`,
  and `second-extension` to an empty string;
- `mmkv_key_sync_key` set 9 times to 360 bytes, where byte `x` of save `j` is
  `(7 * j + 13 * x) mod 256`;
- `removed-extension` deleted.

`rs_config` (multi-process), in order: `sync_11` set to `0a 01`, `sync_12` to
`0b 01`, then `sync_11` 40 times and `sync_12` 10 times to 40 bytes by the same
formula.
