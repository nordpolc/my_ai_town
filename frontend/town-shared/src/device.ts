// 设备画像：这次打开用的是哪块 GPU、浏览器是不是退到了软件光栅化、一帧要填多少像素。
// 画质「自动」拿它一次定档：独显和 Apple 芯片给「高」，集显和超大屏幕给「中」，软件渲染给「低」——
// 软件渲染（SwiftShader、llvmpipe）上开哪一档都不流畅，只能少画几层，同时提醒玩家去开硬件加速。
// 只在第一次问的时候建一次 WebGL context，之后读缓存；试探用的 context 立刻释放，不占槽位。
import { isTouch } from './platform'
import type { Quality } from './quality'

export interface DeviceProfile {
  /** UNMASKED_RENDERER_WEBGL 的显卡名；读不到时为空串（Safari 一般写 "Apple GPU"） */
  gpu: string
  /** 只能用软件光栅化 */
  software: boolean
  /** 一帧要填的像素：视口面积 × 像素比（上限 2）的平方 */
  pixels: number
  touch: boolean
}

/** 独显与 Apple 芯片：体积光、倒影、散景都吃得住，给「高」 */
const STRONG = /apple m\d|apple gpu|nvidia|geforce|rtx|gtx|quadro|radeon rx|radeon pro|arc [ab]\d/i
/** 集显：能画，但按「高」的两倍像素比填十几遍会掉到 20 帧上下，给「中」 */
const WEAK =
  /intel|uhd graphics|hd graphics|iris|mali|adreno|powervr|radeon\(tm\) graphics|radeon graphics|vega \d|gma/i
/** 软件光栅化：浏览器没在用显卡 */
const SOFTWARE = /swiftshader|llvmpipe|softpipe|software|basic render|mesa offscreen/i

let cached: DeviceProfile | null = null

function probe(): DeviceProfile {
  let gpu = ''
  let software = false
  try {
    const canvas = document.createElement('canvas')
    // failIfMajorPerformanceCaveat：只有软件光栅化时拿不到 context，这是最可靠的信号
    const strict = canvas.getContext('webgl2', {
      powerPreference: 'high-performance',
      failIfMajorPerformanceCaveat: true,
    })
    const loose =
      strict ??
      (document.createElement('canvas').getContext('webgl2', {
        powerPreference: 'high-performance',
      }) as WebGL2RenderingContext | null)
    // 有 context、但严格那份拿不到：浏览器只能用软件光栅化
    software = !!loose && !strict
    const info = loose?.getExtension('WEBGL_debug_renderer_info')
    if (loose && info) gpu = String(loose.getParameter(info.UNMASKED_RENDERER_WEBGL) ?? '')
    // 完全没有 WebGL 也按软件处理：至少别让玩家一进门就吃满后处理
    if (!loose || SOFTWARE.test(gpu)) software = true
    loose?.getExtension('WEBGL_lose_context')?.loseContext()
  } catch {
    // 老浏览器不认这些参数时按硬件处理：别把能跑的设备一进门就降到最低
  }
  const ratio = Math.min(typeof devicePixelRatio === 'number' ? devicePixelRatio : 1, 2)
  const pixels = Math.max(1, innerWidth) * Math.max(1, innerHeight) * ratio * ratio
  return { gpu, software, pixels, touch: isTouch() }
}

/** 这台设备的画像；第一次问的时候探测，之后读缓存 */
export function deviceProfile(): DeviceProfile {
  if (!cached) cached = probe()
  return cached
}

/** 「自动」在这一台设备上该用哪一档；玩家手动选过的档不经过这里 */
export function suggestedQuality(profile = deviceProfile()): Quality {
  if (profile.software) return 'low'
  if (profile.touch) return 'mid'
  if (STRONG.test(profile.gpu)) return 'high'
  // 认得出的集显、认不出的显卡：2.5K 以上再降到「低」，其余给「中」
  if (WEAK.test(profile.gpu) && profile.pixels > 9e6) return 'low'
  return 'mid'
}
