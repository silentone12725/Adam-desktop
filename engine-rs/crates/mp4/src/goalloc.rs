//! How much room Go leaves after a byte slice, which decides how far a slice expression may reach past the data.
//!
//! The fork reads a box body with `io.ReadAll`, and slices sample data out of it as `data[lo:hi]`, which Go
//! allows up to the slice's *capacity*, not its length. Bytes between the two are zeros. This module computes that
//! capacity the way Go 1.26 and later do (an `io.ReadAll` result is copied into a slice sized by the allocator's
//! size classes), so a damaged stream reads the same zeros here.

/// Go's small-object size classes for objects without pointers, up to 32 KiB.
const SIZE_CLASSES: [usize; 67] = [
    8, 16, 24, 32, 48, 64, 80, 96, 112, 128, 144, 160, 176, 192, 208, 224, 240, 256, 288, 320, 352, 384, 416, 448, 480,
    512, 576, 640, 704, 768, 896, 1024, 1152, 1280, 1408, 1536, 1792, 2048, 2304, 2688, 3072, 3200, 3456, 4096, 4864,
    5376, 6144, 6528, 6784, 6912, 8192, 9472, 9728, 10240, 10880, 12288, 13568, 14336, 16384, 18432, 19072, 20480,
    21760, 24576, 27264, 28672, 32768,
];

const PAGE: usize = 8192;

/// The size of the block Go allocates for `n` bytes of a pointer-free type.
pub fn round_up_size(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    if n <= 32768 {
        return SIZE_CLASSES[SIZE_CLASSES.partition_point(|&c| c < n)];
    }
    n.div_ceil(PAGE) * PAGE
}

/// The capacity of the slice `io.ReadAll` returns for a body of `n` bytes: its first buffer holds 512 bytes and is
/// kept while the body leaves it at least a sixteenth free; otherwise the result is copied into a slice of exactly
/// `n` bytes, which the allocator rounds up.
pub fn read_all_cap(n: usize) -> usize {
    if n <= 480 { 512 } else { round_up_size(n) }
}
