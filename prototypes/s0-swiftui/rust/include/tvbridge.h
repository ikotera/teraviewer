// tvbridge（Rust の静的ライブラリ）の C ABI。Swift からはブリッジングヘッダとして読む。
// 手書き（関数が 3 つだけなので cbindgen は使わない）。
#pragma once
#include <stddef.h>
#include <stdint.h>

typedef struct TvBytes {
    uint8_t *ptr;
    size_t len;
    int32_t err;
} TvBytes;

const char *tv_version(void);
TvBytes tv_read_file(const char *path);
void tv_bytes_free(TvBytes b);
