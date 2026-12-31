//! 점수표와 신경망 — `src/data/lang_judge.bin` 을 읽는다.
//!
//! 파일은 `ULJ1` 뒤에 언어 모델 일곱 개(글자 n-gram, Witten-Bell 되물림)와 작은 신경망이 이어진다. n-gram 은 28비트
//! 해시로 찾고 횟수는 1바이트로 줄여 담았다. 글자열 자체는 들어 있지 않다. 만드는 법은 `tools/lang-judge/README.md`.

use std::sync::LazyLock;

static DATA: &[u8] = include_bytes!("../data/lang_judge.bin");

pub(super) static MODEL: LazyLock<Model> = LazyLock::new(|| Model::parse(DATA));

/// 특징 수(신경망 입력).
pub(super) const FEATURES: usize = 33;
const HIDDEN: [usize; 2] = [24, 16];
/// 갈래 수(신경망 출력): 한글·영어·영어+조사·명령.
pub(super) const KINDS: usize = 4;

/// 낱말의 처음·끝 표시.
const BEGIN: char = '\u{2}';
const END: char = '\u{3}';
/// 처음 보는 글자의 바닥 확률(글자 종류 80가지로 본다).
const FLOOR: f64 = 1.0 / 80.0;

pub(super) struct Model {
    /// 한글 낱말(자모로 푼 것)
    pub ko: Lm,
    /// 영어 낱말(소문자)
    pub en: Lm,
    /// 영어 뒤에 붙는 조사·어미
    pub suffix: Lm,
    /// 영어 글의 꼴(낱말은 `A` 하나, 나머지는 부호 그대로)
    pub shape_en: Lm,
    /// 한글 글의 꼴
    pub shape_ko: Lm,
    /// 명령에 나오는 낱말
    pub command: Lm,
    /// 명령의 꼴
    pub shape_command: Lm,
    net: Net,
}

impl Model {
    fn parse(data: &'static [u8]) -> Self {
        let mut r = Reader(data);
        assert_eq!(r.take(4), b"ULJ1", "lang_judge.bin 형식");
        let model = Self {
            ko: Lm::read(&mut r),
            en: Lm::read(&mut r),
            suffix: Lm::read(&mut r),
            shape_en: Lm::read(&mut r),
            shape_ko: Lm::read(&mut r),
            command: Lm::read(&mut r),
            shape_command: Lm::read(&mut r),
            net: Net::read(&mut r),
        };
        assert!(r.0.is_empty(), "lang_judge.bin 길이");
        model
    }

    pub fn score(&self, features: &[f64; FEATURES]) -> [f64; KINDS] {
        self.net.run(features)
    }
}

struct Reader(&'static [u8]);

impl Reader {
    fn take(&mut self, n: usize) -> &'static [u8] {
        let (head, tail) = self.0.split_at(n);
        self.0 = tail;
        head
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().expect("4바이트"))
    }

    fn f32(&mut self) -> f64 {
        f64::from(f32::from_le_bytes(
            self.take(4).try_into().expect("4바이트"),
        ))
    }

    fn floats(&mut self, n: usize) -> Vec<f64> {
        (0..n).map(|_| self.f32()).collect()
    }
}

/// 해시 → 횟수 표. 해시 앞 12비트로 칸을 고르고 칸 안에서 뒤 16비트를 이분 탐색한다.
struct Table {
    buckets: Vec<u32>,
    keys: &'static [u8],
    values: &'static [u8],
    len: usize,
}

const BUCKETS: usize = 4096;

impl Table {
    /// `columns` 는 키마다 딸린 값의 수.
    fn read(r: &mut Reader, columns: usize) -> Self {
        let len = r.u32() as usize;
        let buckets = (0..=BUCKETS).map(|_| r.u32()).collect();
        Self {
            buckets,
            keys: r.take(len * 2),
            values: r.take(len * columns),
            len,
        }
    }

    fn find(&self, hash: u64) -> Option<usize> {
        let folded = (hash ^ (hash >> 32)).wrapping_mul(0x9E37_79B1_85EB_CA87) >> 36;
        let bucket = (folded >> 16) as usize;
        let want = (folded & 0xffff) as u16;
        let (mut lo, mut hi) = (
            self.buckets[bucket] as usize,
            self.buckets[bucket + 1] as usize,
        );
        while lo < hi {
            let mid = usize::midpoint(lo, hi);
            let key = u16::from_le_bytes([self.keys[mid * 2], self.keys[mid * 2 + 1]]);
            match key.cmp(&want) {
                std::cmp::Ordering::Equal => return Some(mid),
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }

    fn value(&self, at: usize, column: usize) -> f64 {
        count_of(self.values[column * self.len + at])
    }

    fn get(&self, hash: u64) -> f64 {
        self.find(hash).map_or(0.0, |at| self.value(at, 0))
    }
}

/// 1바이트 코드 → 횟수. 48 미만은 그대로, 그 위는 5%씩 커진다.
fn count_of(code: u8) -> f64 {
    static COUNTS: LazyLock<[f64; 256]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let i = i32::try_from(i).expect("256 이하");
            if i < 48 {
                f64::from(i)
            } else {
                48.0 * 1.05_f64.powi(i - 48)
            }
        })
    });
    COUNTS[usize::from(code)]
}

fn hash_context(context: &[char]) -> u64 {
    context.iter().fold(0xcbf2_9ce4_8422_2325, |x, &c| {
        let x = (x ^ u64::from(c)).wrapping_mul(0x0100_0000_01b3);
        x ^ (x >> 29)
    })
}

fn hash_next(context: u64, next: char) -> u64 {
    (context ^ 0x9e37_79b9_7f4a_7c15)
        .wrapping_mul(0x2545_F491_4F6C_DD1D)
        .rotate_left(17)
        ^ u64::from(next).wrapping_mul(0x9E37_79B1_85EB_CA87)
}

/// 글자 n-gram 언어 모델. 통째로 본 낱말의 횟수(`words`)를 `mix` 비율로 섞는다.
pub(super) struct Lm {
    order: usize,
    mix: f64,
    total: f64,
    /// 앞 글자열 → (횟수, 뒤에 온 글자 종류 수)
    contexts: Table,
    /// 앞 글자열 + 다음 글자 → 횟수
    nexts: Table,
    words: Table,
}

impl Lm {
    fn read(r: &mut Reader) -> Self {
        Self {
            order: usize::from(r.take(1)[0]),
            mix: r.f32(),
            total: r.f32(),
            contexts: Table::read(r, 2),
            nexts: Table::read(r, 1),
            words: Table::read(r, 1),
        }
    }

    fn probability(&self, text: &[char], at: usize) -> f64 {
        let mut p = FLOOR;
        for back in 0..self.order {
            let context = hash_context(&text[at - back..at]);
            let Some(slot) = self.contexts.find(context) else {
                break;
            };
            let (seen, kinds) = (self.contexts.value(slot, 0), self.contexts.value(slot, 1));
            p = (self.nexts.get(hash_next(context, text[at])) + kinds * p) / (seen + kinds);
        }
        p
    }

    /// 낱말의 로그 확률. `ended` 가 거짓이면 아직 치는 중인 앞부분으로 본다.
    pub fn log_prob(&self, word: &[char], ended: bool) -> f64 {
        let mut text = vec![BEGIN; self.order - 1];
        text.extend(word);
        if ended {
            text.push(END);
        }
        let sum: f64 = (self.order - 1..text.len())
            .map(|at| self.probability(&text, at).ln())
            .sum();
        if !ended {
            return sum;
        }
        let whole = self.count(word) / self.total;
        (self.mix * whole + (1.0 - self.mix) * sum.exp())
            .max(1e-300)
            .ln()
    }

    /// 통째로 본 횟수.
    pub fn count(&self, word: &[char]) -> f64 {
        self.words.get(hash_context(word))
    }

    /// 통째로 본 비율의 로그(못 본 낱말도 바닥값이 있다).
    pub fn log_share(&self, word: &[char]) -> f64 {
        ((self.count(word) + 0.3) / self.total).ln()
    }
}

struct Layer {
    weights: Vec<f64>,
    bias: Vec<f64>,
}

struct Net {
    mean: Vec<f64>,
    deviation: Vec<f64>,
    layers: Vec<Layer>,
}

impl Net {
    fn read(r: &mut Reader) -> Self {
        let (mean, deviation) = (r.floats(FEATURES), r.floats(FEATURES));
        let mut inputs = FEATURES;
        let layers = HIDDEN
            .into_iter()
            .chain([KINDS])
            .map(|outputs| {
                let layer = Layer {
                    weights: r.floats(inputs * outputs),
                    bias: r.floats(outputs),
                };
                inputs = outputs;
                layer
            })
            .collect();
        Self {
            mean,
            deviation,
            layers,
        }
    }

    fn run(&self, features: &[f64; FEATURES]) -> [f64; KINDS] {
        let mut x: Vec<f64> = features
            .iter()
            .zip(&self.mean)
            .zip(&self.deviation)
            .map(|((v, m), d)| (v - m) / d)
            .collect();
        for (i, layer) in self.layers.iter().enumerate() {
            let last = i + 1 == self.layers.len();
            x = layer
                .weights
                .chunks_exact(x.len())
                .zip(&layer.bias)
                .map(|(row, bias)| {
                    let v = row.iter().zip(&x).map(|(w, x)| w * x).sum::<f64>() + bias;
                    if last { v } else { v.max(0.0) }
                })
                .collect();
        }
        x.try_into().expect("출력 수는 KINDS")
    }
}
