// A C program calling a function written in Rust.
#include <stdint.h>
#include <stdio.h>
#include <string.h>

uint32_t rs_checksum(const uint8_t *data, size_t len);  // from libch10_ffi.a

int main(void) {
    const char *msg = "hello";
    printf("rs_checksum(\"%s\") = 0x%08x\n", msg, rs_checksum((const uint8_t *)msg, strlen(msg)));
    return 0;
}
