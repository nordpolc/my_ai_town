//! 村民闲下来时的随机踱步。不用模型：内核没有随机数依赖，用确定性的 splitmix64 把
//! 当前分钟数和人物编号搅成骰子，同一份存档走出一样的路。
//!
//! 只在人能自由走动时动（`can_walk_freely`，睡着、受伤、手上有活都不算），一次在
//! 半径内挑一个走得到的点走过去，到了歇一到六分钟再挑下一个。抽不到能站的点、走到
//! 一半被挡住就放弃这一段先歇着，不会卡在墙里，也不会把位置推到海面或陡坡上。
use crate::avatar::{distance, Obstacle, Point, Spot, WalkMap, RADIUS};
use crate::World;

/// 一次挑点的最大半径（米）；连着走不动就翻倍。
const WANDER_RADIUS: f64 = 6.0;
/// 一次抽几个候选点。
const WANDER_TRIES: usize = 8;
/// 到了以后歇多久（模拟分钟）。
const REST_MINUTES: (f64, f64) = (1.0, 6.0);
/// 被挡住或者抽不到点时先歇多久。
const STUCK_MINUTES: f64 = 0.3;
/// 太近的点不值得走一趟（米）。
const MIN_STEP_METRES: f64 = 0.8;

/// 一个村民这一趟踱步的状态。可序列化：读档接着走，读不到就重新挑。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Wander {
    /// 这一段要走的点（同一空间），挑点时就核对过直线可走，所以通常只有一个
    points: Vec<Spot>,
    next: usize,
    /// 走到头以后歇到什么时候（模拟分钟）
    rest_until: f64,
    /// 连着几次走不动，用来放大下次挑点的范围
    stuck: u8,
}

impl Wander {
    /// 第一次接手这个人的踱步：先歇一小会儿再动。全镇同时读档时各自歇不同的时长，
    /// 免得一读进来所有闲人一起起步。
    fn new(now: f64, seed: u64) -> Self {
        Self {
            points: Vec::new(),
            next: 0,
            rest_until: now + dice(seed, 0x2C71) * REST_MINUTES.1,
            stuck: 0,
        }
    }
}

/// 一个 64 位扰动（splitmix64 的收尾混合）。
fn mix(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// 确定性的 [0,1) 骰子：同样的种子和盐给出同样的数。
fn dice(seed: u64, salt: u64) -> f64 {
    let h = mix(seed ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// 人物编号折成一个种子，FNV-1a。
fn id_seed(id: &str) -> u64 {
    id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

impl World {
    /// 闲着的村民随机踱一 step 分钟。不跨空间；有定向行走（`free_walk`）时不接管。
    pub(crate) fn advance_wander(&mut self, actor: &str, now: f64, step: f64) {
        let Some(here) = self.actor_spot(actor) else {
            return;
        };
        let obstacles = self.avatar_obstacles();
        let Some(map) = self.walk_map.as_ref().filter(|m| m.roam) else {
            return;
        };
        let Some(a) = self.actors.get_mut(actor) else {
            return;
        };
        // 队首已经有排好的意图时不挪：那一拍就要起跑，挪开会让它从走不通的地方起步
        if a.player_controlled()
            || a.free_walk.is_some()
            || a.current.pending.is_some()
            || !a.can_walk_freely()
        {
            a.wander = None;
            return;
        }
        let seed = now.to_bits() ^ id_seed(actor);
        let mut wander = a.wander.take().unwrap_or_else(|| Wander::new(now, seed));

        // 歇着：什么也不做，等时间到。
        if now + 1e-9 < wander.rest_until {
            a.wander = Some(wander);
            return;
        }
        if wander.points.is_empty() {
            let radius = WANDER_RADIUS * f64::from(1u8 << wander.stuck.min(2));
            match pick(map, &here, &obstacles, radius, seed) {
                Some(spot) => {
                    wander.points = vec![spot];
                    wander.next = 0;
                }
                None => {
                    wander.stuck = (wander.stuck + 1).min(3);
                    wander.rest_until = now + STUCK_MINUTES;
                    a.wander = Some(wander);
                    return;
                }
            }
        }

        // 沿这一段直线走 metres 米；被挡住就这一段作废。
        let mut walk = here.clone();
        let mut left = step * map.metres_per_minute;
        let mut blocked = false;
        while wander.next < wander.points.len() && left > 1e-9 {
            let dest = wander.points[wander.next].position;
            let d = distance(walk.position, dest);
            let t = if d < 1e-9 { 1. } else { (left / d).min(1.) };
            let p: Point = [
                walk.position[0] + (dest[0] - walk.position[0]) * t,
                walk.position[1] + (dest[1] - walk.position[1]) * t,
            ];
            let Some(locale) = map.locale_at(&walk.space, p, &walk.locale) else {
                blocked = true;
                break;
            };
            let next = Spot {
                locale: locale.to_owned(),
                space: walk.space.clone(),
                position: p,
            };
            if !map.clear(&walk.space, p, &obstacles, RADIUS) {
                blocked = true;
                break;
            }
            walk = next;
            left -= d * t;
            if t >= 1. {
                wander.next += 1;
            } else {
                break;
            }
        }

        if blocked {
            wander.stuck = (wander.stuck + 1).min(3);
            wander.points.clear();
            wander.next = 0;
            wander.rest_until = now + STUCK_MINUTES;
        } else if wander.next >= wander.points.len() {
            wander.points.clear();
            wander.next = 0;
            wander.stuck = 0;
            wander.rest_until = now + rest_minutes(seed);
        }
        if walk.position != here.position || walk.space != here.space {
            a.locus = walk.locus();
            a.current.locale = walk.locale;
        }
        a.wander = Some(wander);
    }
}

/// 这一次歇几分钟（模拟分钟）。
fn rest_minutes(seed: u64) -> f64 {
    REST_MINUTES.0 + dice(seed, 0x5A17) * (REST_MINUTES.1 - REST_MINUTES.0)
}

/// 在半径内抽一个能站、且从 here 直线走得到的点。抽不到为空（调用方先歇一会儿）。
fn pick(
    map: &WalkMap,
    here: &Spot,
    obstacles: &[Obstacle],
    radius: f64,
    seed: u64,
) -> Option<Spot> {
    for i in 0..WANDER_TRIES {
        let angle = dice(seed, i as u64 * 3 + 1) * std::f64::consts::TAU;
        let r = radius * dice(seed, i as u64 * 3 + 2).sqrt();
        let p: Point = [
            here.position[0] + r * angle.cos(),
            here.position[1] + r * angle.sin(),
        ];
        if !p.iter().all(|v| v.is_finite()) || distance(here.position, p) < MIN_STEP_METRES {
            continue;
        }
        let spot = Spot {
            locale: here.locale.clone(),
            space: here.space.clone(),
            position: p,
        };
        if !map.clear(&here.space, p, obstacles, RADIUS)
            || !map.segment_clear(here, &spot, obstacles)
        {
            continue;
        }
        // 地名最后算：草地要扫完全部格子，先判能不能站能省掉大多数白算
        let Some(locale) = map.locale_at(&here.space, p, &here.locale) else {
            continue;
        };
        return Some(Spot {
            locale: locale.to_owned(),
            ..spot
        });
    }
    None
}
