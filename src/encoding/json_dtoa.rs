use std::ops::{Mul, Sub};

pub(super) const DIGIT_CAPACITY: usize = 20;

const SIGNIFICAND_BITS: isize = 52;
const EXPONENT_BIAS: isize = 0x3FF;
const EXPONENT_MASK: u64 = 0x7FF0_0000_0000_0000;
const SIGNIFICAND_MASK: u64 = 0x000F_FFFF_FFFF_FFFF;
const HIDDEN_BIT: u64 = 0x0010_0000_0000_0000;
const DIY_SIGNIFICAND_BITS: isize = 64;

#[derive(Clone, Copy)]
struct DiyFp {
    f: u64,
    e: isize,
}

impl DiyFp {
    fn new(f: u64, e: isize) -> DiyFp {
        DiyFp { f, e }
    }

    fn of(value: f64) -> DiyFp {
        let bits = value.to_bits();
        let biased_exponent = ((bits & EXPONENT_MASK) >> SIGNIFICAND_BITS) as isize;
        let significand = bits & SIGNIFICAND_MASK;
        if biased_exponent == 0 {
            DiyFp::new(significand, 1 - EXPONENT_BIAS - SIGNIFICAND_BITS)
        } else {
            DiyFp::new(
                significand + HIDDEN_BIT,
                biased_exponent - EXPONENT_BIAS - SIGNIFICAND_BITS,
            )
        }
    }

    fn normalize(self) -> DiyFp {
        let shift = self.f.leading_zeros();
        DiyFp::new(self.f << shift, self.e - shift as isize)
    }

    fn normalize_boundary(self) -> DiyFp {
        let mut res = self;
        while res.f & (HIDDEN_BIT << 1) == 0 {
            res.f <<= 1;
            res.e -= 1;
        }
        let shift = DIY_SIGNIFICAND_BITS - SIGNIFICAND_BITS - 2;
        DiyFp::new(res.f << shift, res.e - shift)
    }

    fn normalized_boundaries(self) -> (DiyFp, DiyFp) {
        let plus = DiyFp::new((self.f << 1) + 1, self.e - 1).normalize_boundary();
        let mut minus = if self.f == HIDDEN_BIT {
            DiyFp::new((self.f << 2) - 1, self.e - 2)
        } else {
            DiyFp::new((self.f << 1) - 1, self.e - 1)
        };
        minus.f <<= minus.e - plus.e;
        minus.e = plus.e;
        (minus, plus)
    }
}

impl Sub for DiyFp {
    type Output = DiyFp;

    fn sub(self, rhs: DiyFp) -> DiyFp {
        DiyFp::new(self.f - rhs.f, self.e)
    }
}

impl Mul for DiyFp {
    type Output = DiyFp;

    fn mul(self, rhs: DiyFp) -> DiyFp {
        let product = u128::from(self.f) * u128::from(rhs.f);
        let rounded = (product + (1 << 63)) >> 64;
        DiyFp::new(rounded as u64, self.e + rhs.e + 64)
    }
}

fn cached_power(e: isize) -> (DiyFp, isize) {
    let f = -60 - e - 1;
    let k = (f * 78_913) / (1 << 18) + isize::from(f > 0);
    let nlohmann_index = (300 + k + 7) / 8;
    let index = nlohmann_index as usize + 6;
    let decimal_exponent = -(-300 + nlohmann_index * 8);
    (
        DiyFp::new(
            CACHED_POWERS_F_64[index],
            isize::from(CACHED_POWERS_E_64[index]),
        ),
        decimal_exponent,
    )
}

fn largest_pow10(n: u32) -> (usize, u32) {
    match n {
        1_000_000_000.. => (10, 1_000_000_000),
        100_000_000.. => (9, 100_000_000),
        10_000_000.. => (8, 10_000_000),
        1_000_000.. => (7, 1_000_000),
        100_000.. => (6, 100_000),
        10_000.. => (5, 10_000),
        1_000.. => (4, 1_000),
        100.. => (3, 100),
        10.. => (2, 10),
        _ => (1, 1),
    }
}

fn round_weed(digits: &mut [u8], dist: u64, delta: u64, mut rest: u64, ten_kappa: u64) {
    let last = digits.len() - 1;
    while rest < dist
        && delta - rest >= ten_kappa
        && (rest + ten_kappa < dist || dist - rest > rest + ten_kappa - dist)
    {
        digits[last] -= 1;
        rest += ten_kappa;
    }
}

fn generate_digits(
    minus: DiyFp,
    w: DiyFp,
    plus: DiyFp,
    buffer: &mut [u8; DIGIT_CAPACITY],
    mut k: isize,
) -> (usize, isize) {
    let one = DiyFp::new(1 << -plus.e, plus.e);
    let mut delta = (plus - minus).f;
    let mut dist = (plus - w).f;
    let mut p1 = (plus.f >> -one.e) as u32;
    let mut p2 = plus.f & (one.f - 1);
    let (mut n, mut pow10) = largest_pow10(p1);
    let mut len = 0;
    while n > 0 {
        buffer[len] = b'0' + (p1 / pow10) as u8;
        p1 %= pow10;
        len += 1;
        n -= 1;
        let rest = (u64::from(p1) << -one.e) + p2;
        if rest <= delta {
            k += n as isize;
            round_weed(
                &mut buffer[..len],
                dist,
                delta,
                rest,
                u64::from(pow10) << -one.e,
            );
            return (len, k);
        }
        pow10 /= 10;
    }
    loop {
        p2 *= 10;
        buffer[len] = b'0' + (p2 >> -one.e) as u8;
        len += 1;
        p2 &= one.f - 1;
        k -= 1;
        delta *= 10;
        dist *= 10;
        if p2 <= delta {
            round_weed(&mut buffer[..len], dist, delta, p2, one.f);
            return (len, k);
        }
    }
}

pub(super) fn grisu2(value: f64, buffer: &mut [u8; DIGIT_CAPACITY]) -> (usize, isize) {
    let v = DiyFp::of(value);
    let (minus, plus) = v.normalized_boundaries();
    let (cached, k) = cached_power(plus.e);
    let w = v.normalize() * cached;
    let mut plus = plus * cached;
    let mut minus = minus * cached;
    minus.f += 1;
    plus.f -= 1;
    generate_digits(minus, w, plus, buffer, k)
}

#[rustfmt::skip]
static CACHED_POWERS_F_64: [u64; 87] = [
    0xfa8fd5a0081c0288, 0xbaaee17fa23ebf76,
    0x8b16fb203055ac76, 0xcf42894a5dce35ea,
    0x9a6bb0aa55653b2d, 0xe61acf033d1a45df,
    0xab70fe17c79ac6ca, 0xff77b1fcbebcdc4f,
    0xbe5691ef416bd60c, 0x8dd01fad907ffc3c,
    0xd3515c2831559a83, 0x9d71ac8fada6c9b5,
    0xea9c227723ee8bcb, 0xaecc49914078536d,
    0x823c12795db6ce57, 0xc21094364dfb5637,
    0x9096ea6f3848984f, 0xd77485cb25823ac7,
    0xa086cfcd97bf97f4, 0xef340a98172aace5,
    0xb23867fb2a35b28e, 0x84c8d4dfd2c63f3b,
    0xc5dd44271ad3cdba, 0x936b9fcebb25c996,
    0xdbac6c247d62a584, 0xa3ab66580d5fdaf6,
    0xf3e2f893dec3f126, 0xb5b5ada8aaff80b8,
    0x87625f056c7c4a8b, 0xc9bcff6034c13053,
    0x964e858c91ba2655, 0xdff9772470297ebd,
    0xa6dfbd9fb8e5b88f, 0xf8a95fcf88747d94,
    0xb94470938fa89bcf, 0x8a08f0f8bf0f156b,
    0xcdb02555653131b6, 0x993fe2c6d07b7fac,
    0xe45c10c42a2b3b06, 0xaa242499697392d3,
    0xfd87b5f28300ca0e, 0xbce5086492111aeb,
    0x8cbccc096f5088cc, 0xd1b71758e219652c,
    0x9c40000000000000, 0xe8d4a51000000000,
    0xad78ebc5ac620000, 0x813f3978f8940984,
    0xc097ce7bc90715b3, 0x8f7e32ce7bea5c70,
    0xd5d238a4abe98068, 0x9f4f2726179a2245,
    0xed63a231d4c4fb27, 0xb0de65388cc8ada8,
    0x83c7088e1aab65db, 0xc45d1df942711d9a,
    0x924d692ca61be758, 0xda01ee641a708dea,
    0xa26da3999aef774a, 0xf209787bb47d6b85,
    0xb454e4a179dd1877, 0x865b86925b9bc5c2,
    0xc83553c5c8965d3d, 0x952ab45cfa97a0b3,
    0xde469fbd99a05fe3, 0xa59bc234db398c25,
    0xf6c69a72a3989f5c, 0xb7dcbf5354e9bece,
    0x88fcf317f22241e2, 0xcc20ce9bd35c78a5,
    0x98165af37b2153df, 0xe2a0b5dc971f303a,
    0xa8d9d1535ce3b396, 0xfb9b7cd9a4a7443c,
    0xbb764c4ca7a44410, 0x8bab8eefb6409c1a,
    0xd01fef10a657842c, 0x9b10a4e5e9913129,
    0xe7109bfba19c0c9d, 0xac2820d9623bf429,
    0x80444b5e7aa7cf85, 0xbf21e44003acdd2d,
    0x8e679c2f5e44ff8f, 0xd433179d9c8cb841,
    0x9e19db92b4e31ba9, 0xeb96bf6ebadf77d9,
    0xaf87023b9bf0ee6b,
];

#[rustfmt::skip]
static CACHED_POWERS_E_64: [i16; 87] = [
    -1220, -1193, -1166, -1140, -1113, -1087, -1060, -1034, -1007,  -980,
    -954,   -927,  -901,  -874,  -847,  -821,  -794,  -768,  -741,  -715,
    -688,   -661,  -635,  -608,  -582,  -555,  -529,  -502,  -475,  -449,
    -422,   -396,  -369,  -343,  -316,  -289,  -263,  -236,  -210,  -183,
    -157,   -130,  -103,   -77,   -50,   -24,     3,    30,    56,    83,
     109,    136,   162,   189,   216,   242,   269,   295,   322,   348,
     375,    402,   428,   455,   481,   508,   534,   561,   588,   614,
     641,    667,   694,   720,   747,   774,   800,   827,   853,   880,
     907,    933,   960,   986,  1013,  1039,  1066,
];
