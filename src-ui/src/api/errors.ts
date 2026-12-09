// 后端错误 -> 用户能看懂的一句话。
//
// 后端的错误字符串有两种：手写的中文（「至少要留一个标签」这类，本来就好读），
// 和底层库直接透传的英文（reqwest / io / updater 的原始报错）。
// 后者直接怼到提示条上，用户看到的是一串英文加括号。这里只做一件事：
// 认得出的归类成固定说法，认不出的压成一句通用话，原文留在控制台。

const CJK = /[\u4e00-\u9fff]/;

/** 按「具体 → 宽泛」排：timeout 要排在 network 前面，否则被更宽的规则吃掉 */
const RULES: Array<[RegExp, string]> = [
  [/timed?\s?out|timeout/i, '连接超时，检查网络或代理'],
  [/error sending request|failed to connect|connection refused|connection reset|network is unreachable|dns error|dns 解析/i, '连不上服务器，检查网络或代理'],
  [/certificate|ssl|tls|invalid peer/i, 'HTTPS 证书有问题，检查系统时间或代理'],
  [/signature|base64|minisign/i, '安装包校验没通过，请重新下载'],
  [/release json|valid release|endpoint|updater/i, '更新服务器返回的内容不对，稍后重试'],
  [/os error 5\b|access is denied|permission denied/i, '没有权限，可能被杀毒软件或组策略拦下'],
  [/no space left|disk full|os error 112\b/i, '磁盘空间不足'],
  [/being used by another process|os error 32\b/i, '文件正被其他程序占用，关掉它再试'],
];

function translate(raw: string): string {
  for (const [pattern, message] of RULES) {
    if (pattern.test(raw)) return message;
  }
  return '操作失败，请稍后重试';
}

/**
 * 把一条后端错误压成一句话。
 *
 * 已经是中文的原样放行——那多半是后端特意写给人看的。
 * 唯一的例外是「中文前缀：英文尾巴」这种（`保存凭据失败：Error { kind: ... }`）：
 * 前缀留着，尾巴归类，否则整句会被那串英文撑长。
 */
export function humanizeError(raw: unknown): string {
  const text = String(raw ?? '').trim();
  if (!text) return '操作失败，请稍后重试';
  if (!CJK.test(text)) return translate(text);

  const at = text.lastIndexOf('：');
  if (at > 0 && !CJK.test(text.slice(at + 1))) {
    return text.slice(0, at + 1) + translate(text.slice(at + 1));
  }
  return text;
}
