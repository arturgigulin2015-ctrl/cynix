//! KawPoW (вариант ProgPoW 0.9.4 из Ravencoin) на чистом Rust, без внешних библиотек (J-042).
//! Переписан по эталону Ravencoin (`src/crypto/ethash`, Pawel Bylica, Apache-2.0) и сверен с его
//! контрольными примерами. Узлу нужна только **проверка**: она идёт по «лёгкому» кэшу эпохи
//! (~16 МБ), элементы большого DAG вычисляются на лету. Быстрый майнинг на видеокарте — отдельно.
//!
//! Все числа здесь — части алгоритма Ravencoin; поменять любое = другой алгоритм.

const EPOCH_LENGTH: u64 = 7_500;
const LIGHT_CACHE_INIT: u64 = 1 << 24;
const LIGHT_CACHE_GROWTH: u64 = 1 << 17;
const LIGHT_CACHE_ROUNDS: usize = 3;
const FULL_DATASET_INIT: u64 = 1 << 30;
const FULL_DATASET_GROWTH: u64 = 1 << 23;
const DATASET_PARENTS: u32 = 512;
const PERIOD_LENGTH: u64 = 3;
const NUM_REGS: usize = 32;
const NUM_LANES: usize = 16;
const NUM_CACHE_ACCESSES: usize = 11;
const NUM_MATH_OPERATIONS: usize = 18;
const L1_WORDS: usize = 16 * 1024 / 4;
const FNV_PRIME: u32 = 0x0100_0193;
const FNV_OFFSET: u32 = 0x811c_9dc5;
/// "RAVENCOINKAWPOW" по одному символу на слово — дополнение входа Keccak в KawPoW.
const RAVENCOIN_KAWPOW: [u32; 15] = [0x72, 0x41, 0x56, 0x45, 0x4E, 0x43, 0x4F, 0x49, 0x4E, 0x4B, 0x41, 0x57, 0x50, 0x4F, 0x57];

// ------------------------------------------------------------------ Keccak

const RC: [u64; 24] = [
    0x0000_0000_0000_0001,
    0x0000_0000_0000_8082,
    0x8000_0000_0000_808A,
    0x8000_0000_8000_8000,
    0x0000_0000_0000_808B,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8009,
    0x0000_0000_0000_008A,
    0x0000_0000_0000_0088,
    0x0000_0000_8000_8009,
    0x0000_0000_8000_000A,
    0x0000_0000_8000_808B,
    0x8000_0000_0000_008B,
    0x8000_0000_0000_8089,
    0x8000_0000_0000_8003,
    0x8000_0000_0000_8002,
    0x8000_0000_0000_0080,
    0x0000_0000_0000_800A,
    0x8000_0000_8000_000A,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8080,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8008,
];
const RHO: [u32; 24] = [1, 3, 6, 10, 15, 21, 28, 36, 45, 55, 2, 14, 27, 41, 56, 8, 25, 43, 62, 18, 39, 61, 20, 44];
const PI: [usize; 24] = [10, 7, 11, 17, 18, 3, 5, 16, 8, 21, 24, 4, 15, 23, 19, 13, 12, 2, 20, 14, 22, 9, 6, 1];

macro_rules! keccak_f {
    ($name:ident, $t:ty, $rounds:expr) => {
        fn $name(a: &mut [$t; 25]) {
            for &rc in RC.iter().take($rounds) {
                let c: [$t; 5] = std::array::from_fn(|x| a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20]);
                for x in 0..5 {
                    let d = c[(x + 4) % 5] ^ c[(x + 1) % 5].rotate_left(1);
                    for y in 0..5 {
                        a[y * 5 + x] ^= d;
                    }
                }
                let mut cur = a[1];
                for (&j, &r) in PI.iter().zip(RHO.iter()) {
                    let next = a[j];
                    a[j] = cur.rotate_left(r % <$t>::BITS);
                    cur = next;
                }
                for y in 0..5 {
                    let row: [$t; 5] = std::array::from_fn(|x| a[y * 5 + x]);
                    for x in 0..5 {
                        a[y * 5 + x] = row[x] ^ (!row[(x + 1) % 5] & row[(x + 2) % 5]);
                    }
                }
                a[0] ^= rc as $t;
            }
        }
    };
}
keccak_f!(keccak_f1600, u64, 24);
keccak_f!(keccak_f800, u32, 22);

/// Исходный Keccak (дополнение 0x01, не SHA-3), выход `out` байт, скорость `200 − 2·out`.
fn keccak(data: &[u8], out: usize) -> Vec<u8> {
    let rate = 200 - 2 * out;
    let mut st = [0u64; 25];
    let absorb = |block: &[u8], st: &mut [u64; 25]| {
        for (i, w) in block.as_chunks::<8>().0.iter().enumerate() {
            st[i] ^= u64::from_le_bytes(*w);
        }
        keccak_f1600(st);
    };
    let mut chunks = data.chunks_exact(rate);
    for block in chunks.by_ref() {
        absorb(block, &mut st);
    }
    let mut last = vec![0u8; rate];
    let rest = chunks.remainder();
    last[..rest.len()].copy_from_slice(rest);
    last[rest.len()] ^= 0x01;
    last[rate - 1] ^= 0x80;
    absorb(&last, &mut st);
    st.iter().flat_map(|w| w.to_le_bytes()).take(out).collect()
}

type H512 = [u32; 16];

fn words(b: &[u8]) -> Vec<u32> {
    b.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect()
}

fn bytes(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn keccak512(w: &[u32]) -> H512 {
    words(&keccak(&bytes(w), 64)).try_into().expect("16 слов")
}

// ------------------------------------------------------------------ ethash: эпоха

const fn fnv1(u: u32, v: u32) -> u32 {
    u.wrapping_mul(FNV_PRIME) ^ v
}

const fn fnv1a(u: u32, v: u32) -> u32 {
    (u ^ v).wrapping_mul(FNV_PRIME)
}

fn largest_prime(upper: u64) -> u64 {
    let is_prime = |n: u64| n >= 2 && (2..).take_while(|d| d * d <= n).all(|d| !n.is_multiple_of(d));
    (2..=upper).rev().find(|&n| is_prime(n)).unwrap_or(2)
}

/// Эпоха KawPoW: лёгкий кэш, число 1024-битных элементов DAG и кэш L1 (первые 16 КБ DAG).
pub struct Epoch {
    pub number: u64,
    light: Vec<H512>,
    full_items: u32,
    l1: Vec<u32>,
}

impl Epoch {
    /// Построить эпоху (~16 МБ, около секунды). Меняется раз в 7500 блоков.
    pub fn new(number: u64) -> Self {
        let n = largest_prime((LIGHT_CACHE_INIT + number * LIGHT_CACHE_GROWTH) / 64) as usize;
        let full_items = largest_prime((FULL_DATASET_INIT + number * FULL_DATASET_GROWTH) / 128) as u32;
        let seed = epoch_seed(number).to_vec();
        let mut light: Vec<H512> = Vec::with_capacity(n);
        let mut item: H512 = words(&keccak(&seed, 64)).try_into().expect("16 слов");
        light.push(item);
        for _ in 1..n {
            item = keccak512(&item);
            light.push(item);
        }
        for _ in 0..LIGHT_CACHE_ROUNDS {
            for i in 0..n {
                let v = light[i][0] as usize % n;
                let w = (n + i - 1) % n;
                let x: H512 = std::array::from_fn(|k| light[v][k] ^ light[w][k]);
                light[i] = keccak512(&x);
            }
        }
        let mut e = Self { number, light, full_items, l1: Vec::new() };
        e.l1 = (0..(L1_WORDS / 64) as u32).flat_map(|i| e.item_2048(i)).collect();
        e
    }

    fn item_512(&self, index: u64) -> H512 {
        let n = self.light.len() as u64;
        let seed = index as u32;
        let mut mix = self.light[(index % n) as usize];
        mix[0] ^= seed;
        mix = keccak512(&mix);
        for j in 0..DATASET_PARENTS {
            let t = fnv1(seed ^ j, mix[(j % 16) as usize]);
            let parent = &self.light[(u64::from(t) % n) as usize];
            mix = std::array::from_fn(|k| fnv1(mix[k], parent[k]));
        }
        keccak512(&mix)
    }

    fn item_2048(&self, index: u32) -> [u32; 64] {
        let mut out = [0u32; 64];
        for (k, part) in out.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            part.copy_from_slice(&self.item_512(u64::from(index) * 4 + k as u64));
        }
        out
    }
}

/// Seed эпохи ethash: Keccak-256, применённый `number` раз к 32 нулям. Его ждут майнеры видеокарт.
pub fn epoch_seed(number: u64) -> [u8; 32] {
    let mut seed = vec![0u8; 32];
    for _ in 0..number {
        seed = keccak(&seed, 32);
    }
    seed.try_into().expect("32 байта")
}

pub const fn epoch_of(height: u64) -> u64 {
    height / EPOCH_LENGTH
}

// ------------------------------------------------------------------ ProgPoW

struct Kiss99 {
    z: u32,
    w: u32,
    jsr: u32,
    jcong: u32,
}

impl Kiss99 {
    fn next(&mut self) -> u32 {
        self.z = 36_969u32.wrapping_mul(self.z & 0xffff).wrapping_add(self.z >> 16);
        self.w = 18_000u32.wrapping_mul(self.w & 0xffff).wrapping_add(self.w >> 16);
        self.jcong = 69_069u32.wrapping_mul(self.jcong).wrapping_add(1_234_567);
        self.jsr ^= self.jsr << 17;
        self.jsr ^= self.jsr >> 13;
        self.jsr ^= self.jsr << 5;
        ((self.z << 16).wrapping_add(self.w) ^ self.jcong).wrapping_add(self.jsr)
    }
}

/// Состояние генератора программы периода: KISS99 и перестановки регистров.
#[derive(Clone)]
struct MixRng {
    rng: [u32; 4],
    dst: [u32; NUM_REGS],
    src: [u32; NUM_REGS],
    dst_i: usize,
    src_i: usize,
}

impl MixRng {
    fn new(seed: [u32; 2]) -> Self {
        let z = fnv1a(FNV_OFFSET, seed[0]);
        let w = fnv1a(z, seed[1]);
        let jsr = fnv1a(w, seed[0]);
        let jcong = fnv1a(jsr, seed[1]);
        let mut k = Kiss99 { z, w, jsr, jcong };
        let mut dst: [u32; NUM_REGS] = std::array::from_fn(|i| i as u32);
        let mut src = dst;
        for i in (2..=NUM_REGS).rev() {
            dst.swap(i - 1, (k.next() % i as u32) as usize);
            src.swap(i - 1, (k.next() % i as u32) as usize);
        }
        Self { rng: [k.z, k.w, k.jsr, k.jcong], dst, src, dst_i: 0, src_i: 0 }
    }

    fn rnd(&mut self) -> u32 {
        let [z, w, jsr, jcong] = self.rng;
        let mut k = Kiss99 { z, w, jsr, jcong };
        let v = k.next();
        self.rng = [k.z, k.w, k.jsr, k.jcong];
        v
    }

    fn next_dst(&mut self) -> usize {
        let v = self.dst[self.dst_i % NUM_REGS];
        self.dst_i += 1;
        v as usize
    }

    fn next_src(&mut self) -> usize {
        let v = self.src[self.src_i % NUM_REGS];
        self.src_i += 1;
        v as usize
    }
}

fn random_math(a: u32, b: u32, sel: u32) -> u32 {
    match sel % 11 {
        1 => a.wrapping_mul(b),
        2 => ((u64::from(a) * u64::from(b)) >> 32) as u32,
        3 => a.min(b),
        4 => a.rotate_left(b & 31),
        5 => a.rotate_right(b & 31),
        6 => a & b,
        7 => a | b,
        8 => a ^ b,
        9 => a.leading_zeros() + b.leading_zeros(),
        10 => a.count_ones() + b.count_ones(),
        _ => a.wrapping_add(b),
    }
}

fn random_merge(a: &mut u32, b: u32, sel: u32) {
    let x = (sel >> 16) % 31 + 1;
    *a = match sel % 4 {
        0 => a.wrapping_mul(33).wrapping_add(b),
        1 => (*a ^ b).wrapping_mul(33),
        2 => a.rotate_left(x) ^ b,
        _ => a.rotate_right(x) ^ b,
    };
}

type Mix = [[u32; NUM_REGS]; NUM_LANES];

fn round(e: &Epoch, r: usize, mix: &mut Mix, mut st: MixRng) {
    let num_items = e.full_items / 2;
    let item = e.item_2048(mix[r % NUM_LANES][0] % num_items);
    for i in 0..NUM_CACHE_ACCESSES.max(NUM_MATH_OPERATIONS) {
        if i < NUM_CACHE_ACCESSES {
            let (src, dst, sel) = (st.next_src(), st.next_dst(), st.rnd());
            for lane in mix.iter_mut() {
                let off = lane[src] as usize % L1_WORDS;
                random_merge(&mut lane[dst], e.l1[off], sel);
            }
        }
        if i < NUM_MATH_OPERATIONS {
            let src_rnd = st.rnd() % (NUM_REGS * (NUM_REGS - 1)) as u32;
            let src1 = (src_rnd % NUM_REGS as u32) as usize;
            let mut src2 = (src_rnd / NUM_REGS as u32) as usize;
            if src2 >= src1 {
                src2 += 1;
            }
            let sel1 = st.rnd();
            let dst = st.next_dst();
            let sel2 = st.rnd();
            for lane in mix.iter_mut() {
                let data = random_math(lane[src1], lane[src2], sel1);
                random_merge(&mut lane[dst], data, sel2);
            }
        }
    }
    const PER_LANE: usize = 64 / NUM_LANES;
    let mut dsts = [0usize; PER_LANE];
    let mut sels = [0u32; PER_LANE];
    for i in 0..PER_LANE {
        dsts[i] = if i == 0 { 0 } else { st.next_dst() };
        sels[i] = st.rnd();
    }
    for (l, lane) in mix.iter_mut().enumerate() {
        let off = ((l ^ r) % NUM_LANES) * PER_LANE;
        for i in 0..PER_LANE {
            random_merge(&mut lane[dsts[i]], item[off + i], sels[i]);
        }
    }
}

fn hash_mix(e: &Epoch, height: u64, seed: [u32; 2]) -> [u32; 8] {
    let z = fnv1a(FNV_OFFSET, seed[0]);
    let w = fnv1a(z, seed[1]);
    let mut mix: Mix = [[0; NUM_REGS]; NUM_LANES];
    for (l, lane) in mix.iter_mut().enumerate() {
        let jsr = fnv1a(w, l as u32);
        let jcong = fnv1a(jsr, l as u32);
        let mut k = Kiss99 { z, w, jsr, jcong };
        for v in lane.iter_mut() {
            *v = k.next();
        }
    }
    let period = height / PERIOD_LENGTH;
    let st = MixRng::new([period as u32, (period >> 32) as u32]);
    for r in 0..64 {
        round(e, r, &mut mix, st.clone());
    }
    let mut out = [FNV_OFFSET; 8];
    for (l, lane) in mix.iter().enumerate() {
        let lane_hash = lane.iter().fold(FNV_OFFSET, |h, &v| fnv1a(h, v));
        out[l % 8] = fnv1a(out[l % 8], lane_hash);
    }
    out
}

/// Первый Keccak-f800: заголовок + nonce + "RAVENCOINKAWPOW" → 8 слов (из них 2 — зерно смеси).
fn seed_state(header_hash: &[u8; 32], nonce: u64) -> [u32; 8] {
    let mut st = [0u32; 25];
    st[..8].copy_from_slice(&words(header_hash));
    st[8] = nonce as u32;
    st[9] = (nonce >> 32) as u32;
    st[10..].copy_from_slice(&RAVENCOIN_KAWPOW);
    keccak_f800(&mut st);
    st[..8].try_into().expect("8 слов")
}

/// Итоговый хеш по зерну и смеси — дёшево (один Keccak-f800), без DAG.
fn final_hash(state2: &[u32; 8], mix: &[u8; 32]) -> [u8; 32] {
    let mut st = [0u32; 25];
    st[..8].copy_from_slice(state2);
    st[8..16].copy_from_slice(&words(mix));
    st[16..].copy_from_slice(&RAVENCOIN_KAWPOW[..9]);
    keccak_f800(&mut st);
    bytes(&st[..8]).try_into().expect("32 байта")
}

/// Полный хеш KawPoW: (mix_hash, итоговый хеш).
pub fn hash(e: &Epoch, height: u64, header_hash: &[u8; 32], nonce: u64) -> ([u8; 32], [u8; 32]) {
    let state2 = seed_state(header_hash, nonce);
    let mix: [u8; 32] = bytes(&hash_mix(e, height, [state2[0], state2[1]])).try_into().expect("32 байта");
    (mix, final_hash(&state2, &mix))
}

/// Итоговый хеш по присланному mix — без DAG; годится как дешёвый первый фильтр подделок.
pub fn final_from_mix(header_hash: &[u8; 32], nonce: u64, mix: &[u8; 32]) -> [u8; 32] {
    final_hash(&seed_state(header_hash, nonce), mix)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn unhex(s: &str) -> [u8; 32] {
        std::array::from_fn(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex"))
    }

    #[test]
    fn keccak_known_answers() {
        // Keccak-256("") — известное значение (Ethereum).
        assert_eq!(hex(&keccak(b"", 32)), "c5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470");
    }

    #[test]
    fn l1_cache_epoch0_matches_ravencoin() {
        let e = Epoch::new(0);
        let want = [
            2_492_749_011u32,
            430_724_829,
            2_029_256_771,
            3_095_580_433,
            3_583_790_154,
            3_025_086_503,
            805_985_885,
            4_121_693_337,
            2_320_382_801,
            3_763_444_918,
            1_006_127_899,
            1_480_743_010,
            2_592_936_015,
            2_598_973_744,
            3_038_068_233,
            2_754_267_228,
            2_867_798_800,
            2_342_573_634,
            467_767_296,
            246_004_123,
        ];
        assert_eq!(&e.l1[..20], &want);
    }

    /// Контрольные примеры Ravencoin (`src/crypto/ethash/progpow_test_vectors.hpp`,
    /// `src/test/kawpow_tests.cpp`): высота, header_hash, nonce → mix_hash, итоговый хеш.
    #[test]
    fn ravencoin_test_vectors() {
        let cases: [(u64, &str, u64, &str, &str); 14] = [
            (0, "0000000000000000000000000000000000000000000000000000000000000000", 0x0000000000000000, "6e97b47b134fda0c7888802988e1a373affeb28bcd813b6e9a0fc669c935d03a", "e601a7257a70dc48fccc97a7330d704d776047623b92883d77111fb36870f3d1"),
            (49, "63155f732f2bf556967f906155b510c917e48e99685ead76ea83f4eca03ab12b", 0x0000000007073c07, "d36f7e815ee09e74eceb9c96993a3d681edf2bf0921fc7bb710364042db99777", "e7ced124598fd2500a55ad9f9f48e3569327fe50493c77a4ac9799b96efb9463"),
            (50, "9e7248f20914913a73d80a70174c331b1d34f260535ac3631d770e656b5dd922", 0x00000000076e482e, "d6dc634ae837e2785b347648ea515e25e5d8821ae0b95e1c2a9c2d497e0dcfbd", "ab0ad7ef8d8ee317dd12d10310aceed7321d34fb263791c2de5776a6658d177e"),
            (99, "de37e1824c86d35d154cf65a88de6d9286aec4f7f10c3fc9f0fa1bcc2687188d", 0x000000003917afab, "fa706860e5e0e830d5d1d7157e5bea7f5f8a350c7c8612ac1d1fcf2974d64244", "aa85340690f2e907054324a5021937910e15edfd1ef1577231843e7d32ec3a61"),
            (29950, "ac7b55e801511b77e11d52e9599206101550144525b5679f2dab19386f23dcce", 0x005d409dbc23a62a, "5359807b77a74878269c3a3044df8618a576ce8dc52e1c48d927d4a60e7c6b79", "022019e5408683f7f8326b4e46b42864a3a069f17b6151e434fcaedecaadd918"),
            (29999, "e43d7e0bdc8a4a3f6e291a5ed790b9fa1a0948a2b9e33c844888690847de19f5", 0x005db5fa4c2a3d03, "d15de3f9bfedd9b6d0f498273eb3b437115bdc8326c96c6457ac06deb5c9f389", "4e93630b81198752f876b24380999189b7b9366c08222ac05e4237b87114f305"),
            (30000, "d34519f72c97cae8892c277776259db3320820cb5279a299d0ef1e155e5c6454", 0x005db8607994ff30, "de0348b69bf91dfe2c3d3dba6f0132e9048a5284e57b8d9d20adc5f3dc0d3236", "c7953d848cda6e304f77b4c6d735645c8e8508a5e74c9e9814ef37b19087cd6c"),
            (30049, "8b6ce5da0b06d18db7bd8492d9e5717f8b53e7e098d9fef7886d58a6e913ef64", 0x005e2e215a8ca2e7, "975c6a9decc89cba7ace69338d4de8510d9619aef42b1d35d0bef7e0ce0614a9", "c262d8055e288d04b951a844bfca8ba529f5b4d652b408e3942727d7dd90957a"),
            (30050, "c2c46173481b9ced61123d2e293b42ede5a1b323210eb2a684df0874ffe09047", 0x005e30899481055e, "362f2fabdb9699d3634b6499703f939f378ee4eac803396c2b0ed0fe1d154972", "4cd7e6e79e0b63d42b2b06716a919ccc7834077ec727a9ea94edcdaff2fefab8"),
            (30099, "ea42197eb2ba79c63cb5e655b8b1f612c5f08aae1a49ff236795a3516d87bc71", 0x005ea6aef136f88b, "b1196457261bd05ccb387a8ff3fd02687bf496bd7943d89419465289669e27aa", "39d1ebfa783b61a6fa8e9747d0f9f134efae5cfba284a2c80e8deabae6b98676"),
            (59950, "49e15ba4bf501ce8fe8876101c808e24c69a859be15de554bf85dbc095491bd6", 0x02ebe0503bd7b1da, "df3dbb1669fd35dbb0ae96bbea2d498f0c6992cbddd092aeace42dd933505f95", "b8984cf4021c4433f753654848d721f33a0792b4417241f0cf7c7c2db011a54a"),
            (59999, "f5c50ba5c0d6210ddb16250ec3efda178de857b2b1703d8d5403bd0f848e19cf", 0x02edb6275bd221e3, "5017df70e97ca35638cf439cdbe54f30383d335e18eb4a74d6e166736f1038fa", "4cf1fa62f25b577ac822a6a28d55f8b7e3ae7fe983abd868ae00927e68c41016"),
            (170915, "5b3e8dfa1aafd3924a51f33e2d672d8dae32fa528d8b1d378d6e4db0ec5d665d", 0x0000000044975727, "efb29147484c434f1cc59629da90fd0343e3b047407ecd36e9ad973bd51bbac5", "e7e6bb3b2f9acd3864bc86f72f87237eaf475633ef650c726ac80eb0adf116b6"),
            (30000, "ffeeddccbbaa9988776655443322110000112233445566778899aabbccddeeff", 0x123456789abcdef0, "177b565752a375501e11b6d9d3679c2df6197b2cab3a1ba2d6b10b8c71a3d459", "c824bee0418e3cfb7fae56e0d5b3b8b14ba895777feea81c70c0ba947146da69"),
        ];
        let mut epoch: Option<Epoch> = None;
        for (height, header, nonce, mix_want, final_want) in cases {
            if epoch.as_ref().is_none_or(|e| e.number != epoch_of(height)) {
                epoch = Some(Epoch::new(epoch_of(height)));
            }
            let e = epoch.as_ref().expect("эпоха");
            let (mix, fin) = hash(e, height, &unhex(header), nonce);
            assert_eq!(hex(&mix), mix_want, "mix, высота {height}");
            assert_eq!(hex(&fin), final_want, "итог, высота {height}");
            assert_eq!(final_from_mix(&unhex(header), nonce, &mix), fin);
        }
    }
}
