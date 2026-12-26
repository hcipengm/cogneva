/**
 * 拓扑这一族共用的数字写法。
 *
 * 单独一格是因为集群图、拓扑树、资源面读的是同一批读数：同一个数在两处用两种写法
 * 写出来，读者得先决定信哪一个。放在这里，谁都不必从「另一个组件的文件里」取一个
 * 与自己无关的函数——那也让这两张图互相 import，正是拿不准谁先加载的那种结构。
 */

/** 毫核写成「几核」。整数核不写小数位：`2 核` 比 `2.0 核` 少一个要读的字符。 */
export function formatCpu(millicores: number): string {
  if (millicores === 0) return '0';
  if (millicores % 1000 === 0) return `${millicores / 1000} 核`;
  if (millicores < 10) return `${millicores}m`;
  const cores = millicores / 1000;
  const digits = cores < 10 ? 2 : 1;
  return `${Number(cores.toFixed(digits))} 核`;
}

/** Kubernetes 的 CPU quantity → 毫核。认不出的写法返回 null，不猜。 */
export function parseCpuMillicores(raw: string | null | undefined): number | null {
  if (raw == null) return null;
  const value = raw.trim();
  if (!value) return null;
  const match = /^([0-9]+(?:\.[0-9]+)?)(n|u|m|k|K|M|G|T|P|E)?$/.exec(value);
  if (!match) return null;
  const number = Number(match[1]);
  if (!Number.isFinite(number)) return null;
  switch (match[2]) {
    case 'n':
      return number / 1_000_000;
    case 'u':
      return number / 1_000;
    case 'm':
      return number;
    case 'k':
    case 'K':
      return number * 1_000_000;
    case 'M':
      return number * 1_000_000_000;
    case 'G':
      return number * 1_000_000_000_000;
    case 'T':
      return number * 1_000_000_000_000_000;
    case 'P':
      return number * 1_000_000_000_000_000_000;
    case 'E':
      return number * 1_000_000_000_000_000_000_000;
    default:
      return number * 1_000;
  }
}

/** Kubernetes 的字节 quantity → 字节。二进制后缀按 1024，十进制后缀按 1000。 */
export function parseBytesQuantity(raw: string | null | undefined): number | null {
  if (raw == null) return null;
  const value = raw.trim();
  if (!value) return null;
  const match = /^([0-9]+(?:\.[0-9]+)?)(Ki|Mi|Gi|Ti|Pi|Ei|k|K|M|G|T|P|E)?$/.exec(value);
  if (!match) return null;
  const number = Number(match[1]);
  if (!Number.isFinite(number)) return null;
  const binary: Record<string, number> = {
    Ki: 1024,
    Mi: 1024 ** 2,
    Gi: 1024 ** 3,
    Ti: 1024 ** 4,
    Pi: 1024 ** 5,
    Ei: 1024 ** 6,
  };
  if (match[2] && match[2] in binary) return number * binary[match[2]];
  const decimal: Record<string, number> = {
    k: 1e3,
    K: 1e3,
    M: 1e6,
    G: 1e9,
    T: 1e12,
    P: 1e15,
    E: 1e18,
  };
  if (match[2] && match[2] in decimal) return number * decimal[match[2]];
  return number;
}

/** 配额与 LimitRange 的原始 quantity 统一成能直接比较的写法。 */
export function formatQuantity(resource: string, raw: string | null | undefined): string {
  if (raw == null || !raw.trim()) return '—';
  const name = resource.toLowerCase();
  if (name === 'cpu' || name.endsWith('.cpu')) {
    const millicores = parseCpuMillicores(raw);
    return millicores == null ? raw : formatCpu(millicores);
  }
  if (
    name === 'memory' ||
    name === 'storage' ||
    name.endsWith('.memory') ||
    name.endsWith('.storage')
  ) {
    const bytes = parseBytesQuantity(raw);
    return bytes == null ? raw : formatBytes(bytes);
  }
  return raw;
}

/** A finished Job Pod is still useful to inspect, but it no longer competes for
 * node capacity or belongs on the live orbit. */
export function isTerminalPod(pod: { phase: string }): boolean {
  return pod.phase === 'Succeeded' || pod.phase === 'Failed';
}

export function isActivePod(pod: { phase: string }): boolean {
  return !isTerminalPod(pod);
}

/** 字节按 1024 进位。两个有效数字够读：这一面比的是量级，不是账到字节。 */
export function formatBytes(bytes: number): string {
  if (bytes === 0) return '0';
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 10 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

/**
 * 一格用量读数：量到了写数，没量到写「无读数」。
 *
 * 服务端没有样本时发的是 `null`，不是 0——kubelet 的 summary 里没有这个容器，
 * 与「这个容器一格内存都没吃」是两件事：前者要去查采集器，后者是正常。折成 0
 * 的写法（`formatBytes(bytes ?? 0)`）让屏上这两件事长得一模一样，而该做的动作相反。
 */
export function formatUsedBytes(bytes: number | null | undefined): string {
  return bytes == null ? '无读数' : formatBytes(bytes);
}

/**
 * 一个集群叫它什么。
 *
 * 只有一个时叫「本集群」——写「集群 1」会让读者以为还有第二个。多于一个时按位置
 * 编号：Kubernetes 的接口里没有「集群叫什么」这一项，我不替它编一个。
 */
export function clusterName(index: number, total: number): string {
  return total === 1 ? '本集群' : `集群 ${index + 1}`;
}

/** 占比写成百分比。分母为零时是「算不出」，不是「用了 0%」。 */
export function percentOf(part: number, whole: number): string {
  if (whole <= 0) return '—';
  const value = (part / whole) * 100;
  return `${value >= 10 ? Math.round(value) : value.toFixed(1)}%`;
}

/**
 * 一笔钱，从账本的计价单位（百万分之一）写成带币种符号的数。
 *
 * 小额保留四位：一次调用常常是几分钱甚至几厘，两位小数会把它们全印成 ¥0.00，
 * 而那一列正是「这条路径贵不贵」的读数。
 *
 * 币种符号只认三种，其余把币种码原样印出来——网关的计价单位是它自己说了算的，
 * 猜一个符号比印出 `EUR ` 更容易让人读错。
 */
export function money(micros: number, currency: string): string {
  const symbol = currency === 'CNY' ? '¥' : currency === 'USD' ? '$' : `${currency} `;
  const value = micros / 1_000_000;
  const text = Math.abs(value) >= 1 ? value.toFixed(2) : value.toFixed(4);
  return `${symbol}${text}`;
}

/**
 * 本机时区的名字，写成 `UTC+8` 这种能直接对时差的形式。
 *
 * 页面上所有时刻都是用浏览器本地时区渲染的（`toLocaleString` 的默认行为），
 * 而账本、日志、SQL 里记的都是 UTC。两处差八小时的时候，同一件事在页面上是
 * 「10-26 22:00」、在日志里是「10-26 14:00」，读的人会以为其中一个错了——现场
 * 真发生过。所以凡是画出时间轴或读出绝对时刻的地方，都得把时区名字写出来，
 * 而不是让人去猜页面用的是哪一种。
 */
export function localZoneLabel(): string {
  const offsetMinutes = -new Date().getTimezoneOffset();
  const sign = offsetMinutes >= 0 ? '+' : '-';
  const hours = Math.floor(Math.abs(offsetMinutes) / 60);
  const minutes = Math.abs(offsetMinutes) % 60;
  return `UTC${sign}${hours}${minutes > 0 ? `:${String(minutes).padStart(2, '0')}` : ''}`;
}
