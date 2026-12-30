import { useEffect, useState } from 'react';
import {
  connectContribution,
  deleteBackupPackage,
  downloadBackupPackage,
  getBackupRestoreStatus,
  getContributionStatus,
  getQuotaUsage,
  getSearchFallback,
  listBackupPackages,
  startBackupExport,
  startBackupRestore,
  uploadBackupRestorePackage,
} from '@/api/client';
import type { BackupRestorePhase, BackupRestoreState } from '@/api/client';
import { BarList } from '@/ui/plots';
import { useResource } from '@/hooks/useResource';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { resourceKey } from '@/store/frameTick';
import { useServices } from '@/shell/context';
import { useEvalDatasetsStore } from '@/store/evalDatasetsStore';
import { useShell } from '@/shell/store';
import { useTheme } from '@/shell/theme';
import { THEMES } from '@/styles/themes';
import { ThemePicker } from '@/ui/ThemePicker';
import { QuotaLimitsPanel } from '@/views/QuotaLimitsPanel';
import { TaskBudgetPanel } from '@/views/TaskBudgetPanel';
import { Button, Empty, Loading, ReadError, Reading, Readings, Table, ViewFrame } from '@/ui/primitives';

/**
 * 粘贴令牌一行：先选平台，再贴令牌，写进网关。
 *
 * 下拉选平台而不是给两个输入框：一段令牌属于哪一家是它自己的事，是人在贴之前就知道
 * 的那一个选择；两个框并排只会让人把 Gitee 的令牌贴进 GitHub 那格。
 *
 * 写完只报「写入被接受」——这一页的判据是上面那张表在读回来的状态里变成「已连接」，
 * 而那是网关滚动换 Pod 之后的事。把「写入成功」当成「已生效」，人会以为没变化的
 * 那张表是坏的。
 */
function PatRow({ onSaved }: { onSaved: () => void }) {
  const [platform, setPlatform] = useState<'github' | 'gitee'>('github');
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ok: boolean; text: string } | null>(null);

  const save = async () => {
    setBusy(true);
    setResult(null);
    try {
      const r = await connectContribution(platform, token.trim());
      setResult({
        ok: r.ok,
        text: r.ok
          ? `${r.message || '已写入'}。账号 ${r.account ?? '未回报'}。写入 ≠ 生效：网关滚动换 Pod 之后，上面那张表读回来的才是新状态。`
          : r.message || '网关拒绝了这次写入。',
      });
      if (r.ok) {
        setToken('');
        onSaved();
      }
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setResult({
        ok: false,
        text: err?.message?.trim() || `写入失败（HTTP ${err?.status ?? '?'}）`,
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-wrap items-center gap-2 border-t border-[var(--line)] px-4 py-2">
      <span className="text-[11px] text-[var(--muted)]">粘贴令牌</span>
      <select
        value={platform}
        onChange={(event) => setPlatform(event.target.value === 'gitee' ? 'gitee' : 'github')}
        className="border border-[var(--line)] bg-[var(--ink-900)] px-2 py-1 text-[11px] outline-none focus:border-[var(--brass)]"
        style={{ color: 'var(--paper)' }}
      >
        <option value="github">GitHub</option>
        <option value="gitee">Gitee</option>
      </select>
      <input
        type="password"
        value={token}
        onChange={(event) => setToken(event.target.value)}
        placeholder="平台访问令牌；只写不读，这一页不会回显"
        autoComplete="off"
        className="mono w-72 border border-[var(--line)] bg-[var(--ink-900)] px-2 py-1 text-[11px] outline-none focus:border-[var(--brass)]"
        style={{ color: 'var(--paper)' }}
      />
      <Button tone="accent" onClick={() => void save()} disabled={!token.trim() || busy}>
        {busy ? '写入中…' : '写入'}
      </Button>
      {result && (
        <span
          className="w-full text-[11px]"
          style={{ color: result.ok ? 'var(--paper-dim)' : 'var(--warn)' }}
        >
          {result.text}
        </span>
      )}
    </div>
  );
}

/** 这一条能用来做什么：说中文，别把服务端的枚举值原样摆在人眼前。 */
function capabilityLabel(capability: string): string {
  if (capability === 'both') return '检索与抓取';
  if (capability === 'fetch') return '只抓取';
  return '只检索';
}

/** 字节数说人话：一份包几十到几百 MB，看的是量级不是精度。 */
function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(0)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(1)} GB`;
}

function formatStamp(seconds: number): string {
  if (!seconds) return '—';
  return new Date(seconds * 1000).toLocaleString();
}

/**
 * 备份包的导出与下载。
 *
 * 三个事实摆在一起：导出是**异步**的（起一个 Job，跑完包才会出现在列表里）、包住在
 * 这台机器的数据卷上而不是浏览器里、包里没有凭证但装着整库数据。所以按钮按下去之后
 * 这一页说的是「已经起了」，不是「导出好了」——判据是列表里真的多出一份。
 *
 * 「没有凭证但装着整库数据」直接印在导出按钮旁边，不能让用户以为包可以随便传。
 */
function BackupExportSection() {
  const packages = useResource('备份包', listBackupPackages, 30_000);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  // 三种状态，不是两种：`null` 是「问不到集群」。把它折成 false，一趟真在跑的
  // 导出会在 apiserver 打嗝的那一拍从页面上消失——轮询停掉，导出按钮又亮起来。
  // 问不到时退回那条慢拍（`useResource` 自己每 30 秒重读），不做任何断言。
  const runningState = packages.data?.running;
  const running = runningState === true;
  const runningUnknown = runningState === null;

  // 导出一趟要几分钟。只在「有 Job 在跑」时加快节奏，跑完就回到慢拍：
  // 常态下每 30 秒读一次目录没有意义，而轮询不会自己停。
  useEffect(() => {
    if (!running) return;
    // not-a-bound: 页面刷新节拍
    const timer = setInterval(() => packages.refresh(), 5_000);
    return () => clearInterval(timer);
  }, [running, packages.refresh]);

  const started = packages.data?.packages.length ?? 0;

  const start = async () => {
    setBusy(true);
    setMessage(null);
    try {
      const r = await startBackupExport();
      setMessage({
        ok: true,
        text: `已起 ${r.job}。跑完之前下面还看不到它——包写完才会出现在列表里。`,
      });
      packages.refresh();
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setMessage({ ok: false, text: err?.message?.trim() || `起不来（HTTP ${err?.status ?? '?'}）` });
    } finally {
      setBusy(false);
    }
  };

  const remove = async (name: string) => {
    setBusy(true);
    setMessage(null);
    try {
      await deleteBackupPackage(name);
      setMessage({ ok: true, text: `已删掉 ${name}` });
      packages.refresh();
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setMessage({ ok: false, text: err?.message?.trim() || `删不掉（HTTP ${err?.status ?? '?'}）` });
    } finally {
      setBusy(false);
    }
  };

  const download = async (name: string) => {
    setMessage(null);
    try {
      await downloadBackupPackage(name);
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setMessage({ ok: false, text: err?.message?.trim() || `下载失败（HTTP ${err?.status ?? '?'}）` });
    }
  };

  return (
    <section className="border-b border-[var(--line)]">
      <header className="flex items-center gap-3 px-4 py-2">
        <h2 className="text-[12px]">备份包</h2>
        <span className="text-[11px] text-[var(--muted)]">
          导出是一趟跑在集群里的备份；跑完包就出现在下面，可以直接下载
          {running
            ? '；现在有一趟在跑'
            : runningUnknown
              ? '；读不到集群，确认不了现在有没有在跑'
              : ''}
        </span>
        <div className="ml-auto">
          <Button onClick={packages.refresh}>重读</Button>
        </div>
      </header>

      <div className="flex flex-wrap items-center gap-2 border-t border-[var(--line)] px-4 py-2">
        <Button onClick={start} disabled={busy || running}>
          {running ? '正在导出…' : '导出'}
        </Button>
        <span className="text-[11px] text-[var(--muted)]">
          包里没有凭证（凭证只在安全网关），但装着整库数据。只在你能控制的介质上保存和传输它。
        </span>
      </div>

      {message && (
        <p
          className="px-4 py-1 text-[11px]"
          style={{ color: message.ok ? 'var(--paper-dim)' : 'var(--warn)' }}
        >
          {message.text}
        </p>
      )}

      {packages.error ? (
        <ReadError what="备份包" error={packages.error} onRetry={packages.refresh} />
      ) : !packages.data && packages.loading ? (
        <Loading what="备份包" />
      ) : started === 0 ? (
        <Empty>还没有导出过包。点「导出」起一趟，跑完它就出现在这里。</Empty>
      ) : (
        <Table
          columns={[
            { key: 'name', title: '包名', render: (p) => (
              <span className="mono text-[11px]">{p.name}</span>
            ) },
            { key: 'bytes', title: '大小', width: '100px', render: (p) => (
              <span className="mono text-[11px]">{formatBytes(p.bytes)}</span>
            ) },
            { key: 'created_at', title: '写出时间', width: '170px', render: (p) => (
              <span className="text-[11px] text-[var(--muted)]">{formatStamp(p.created_at)}</span>
            ) },
            { key: 'actions', title: '', width: '150px', render: (p) => (
              <div className="flex gap-2">
                <Button onClick={() => download(p.name)}>下载</Button>
                <Button onClick={() => remove(p.name)} disabled={busy}>删除</Button>
              </div>
            ) },
          ]}
          rows={packages.data?.packages ?? []}
          rowKey={(p) => p.name}
        />
      )}
      <p className="px-4 pb-2 text-[11px] text-[var(--muted)]">
        这里的包不受备份卷的保留策略管：它们会一直躺着，直到你点删除。包内含整库数据，下载后
        请放在受控介质上。
      </p>
    </section>
  );
}

const RESTORE_PHASE_LABEL: Record<BackupRestorePhase, string> = {
  uploaded: '已上传，等待确认开始',
  starting: '正在创建恢复 Job',
  quiescing: '正在停写者',
  restoring: '正在恢复数据',
  resuming: '正在恢复业务副本',
  verifying: '正在等待工作负载就绪',
  complete: '恢复完成',
  failed: '恢复失败',
};

function isBackupPackageName(name: string): boolean {
  return name.startsWith('cogneva-backup-') && name.endsWith('.tar.zst');
}

/**
 * 从备份包恢复当前集群。
 *
 * 恢复 Job 会把业务 Deployment（包括网关自己）缩到 0，所以恢复期间页面断线是
 * 正常阶段而不是失败。进度只认数据卷上的持久状态文件；恢复完成后网关自动回来，
 * 页面继续轮询就能读到终态。
 */
function BackupRestoreSection() {
  const { openLlmSetup, openCredentials } = useServices().overlays;
  const [state, setState] = useState<BackupRestoreState | null>(null);
  const [file, setFile] = useState<File | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState<'upload' | 'start' | null>(null);
  const [uploadedBytes, setUploadedBytes] = useState(0);
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const [readError, setReadError] = useState<string | null>(null);

  const refresh = async () => {
    try {
      const result = await getBackupRestoreStatus();
      setState(result.state);
      setReadError(null);
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setReadError(err?.message?.trim() || `读不到恢复状态（HTTP ${err?.status ?? '?'}）`);
    }
  };

  useEffect(() => {
    refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const active = state === null
    ? readError !== null
    : state.phase !== 'complete' && state.phase !== 'failed';
  useEffect(() => {
    if (!active) return;
    // not-a-bound: 页面刷新节拍；恢复期间网关短暂离线时仍继续重试
    const timer = setInterval(refresh, 3_000);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active]);

  const upload = async () => {
    if (!file) return;
    if (!isBackupPackageName(file.name)) {
      setMessage({ ok: false, text: '备份包文件名必须是 cogneva-backup-*.tar.zst' });
      return;
    }
    setBusy('upload');
    setMessage(null);
    setUploadedBytes(0);
    try {
      const result = await uploadBackupRestorePackage(file, setUploadedBytes);
      setMessage({
        ok: true,
        text: `上传完成（${formatBytes(result.total)}，sha256 ${result.sha256.slice(0, 12)}…）。确认后再开始恢复。`,
      });
      await refresh();
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setMessage({ ok: false, text: err?.message?.trim() || `上传失败（HTTP ${err?.status ?? '?'}）` });
    } finally {
      setBusy(null);
    }
  };

  const start = async () => {
    if (!state || !confirmed) return;
    setBusy('start');
    setMessage(null);
    try {
      const result = await startBackupRestore(state.package, true);
      setState({ ...state, phase: 'starting', job: result.job, error: null, message: null });
      setMessage({
        ok: true,
        text: `已起 ${result.job}。恢复期间网关会被暂时缩容，页面断连属正常；恢复完成后会自动重连并显示终态。`,
      });
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setMessage({ ok: false, text: err?.message?.trim() || `启动失败（HTTP ${err?.status ?? '?'}）` });
    } finally {
      setBusy(null);
    }
  };

  const progressPercent = file && file.size > 0
    ? Math.min(100, Math.round((uploadedBytes / file.size) * 100))
    : 0;

  return (
    <section className="border-b border-[var(--line)]">
      <header className="flex items-center gap-3 px-4 py-2">
        <h2 className="text-[12px]">从备份包恢复</h2>
        <span className="text-[11px] text-[var(--muted)]">
          选定包 → 上传 → 显式确认覆盖 → 集群内自治恢复
        </span>
        <div className="ml-auto">
          <Button onClick={refresh}>重读</Button>
        </div>
      </header>

      <div className="flex flex-wrap items-center gap-2 border-t border-[var(--line)] px-4 py-2">
        <input
          type="file"
          accept=".tar.zst,application/zstd"
          onChange={(event) => {
            const picked = event.target.files?.[0] ?? null;
            setFile(picked);
            setUploadedBytes(0);
            setMessage(null);
          }}
          className="text-[11px]"
        />
        <Button onClick={upload} disabled={!file || busy !== null}>
          {busy === 'upload' ? `上传中 ${progressPercent}%` : '上传'}
        </Button>
        {file && file.size > 0 && (
          <span className="text-[11px] text-[var(--muted)]">
            {formatBytes(file.size)}
            {uploadedBytes > 0 ? ` · 已传 ${formatBytes(uploadedBytes)}` : ''}
          </span>
        )}
      </div>

      {state && (
        <div className="flex flex-wrap items-center gap-3 border-t border-[var(--line)] px-4 py-2 text-[11px]">
          <span className="mono">{state.package}</span>
          <span className="text-[var(--muted)]">{RESTORE_PHASE_LABEL[state.phase]}</span>
          {state.job && <span className="mono text-[var(--muted)]">{state.job}</span>}
          {state.package_sha256 && (
            <span className="mono text-[var(--muted)]">sha256 {state.package_sha256.slice(0, 12)}…</span>
          )}
          {state.error && <span style={{ color: 'var(--warn)' }}>{state.error}</span>}
        </div>
      )}

      {state && (state.phase === 'uploaded' || state.phase === 'failed') && (
        <div className="flex flex-wrap items-center gap-2 border-t border-[var(--line)] px-4 py-2">
          <label className="flex items-center gap-2 text-[11px]">
            <input
              type="checkbox"
              checked={confirmed}
              onChange={(event) => setConfirmed(event.target.checked)}
            />
            我确认恢复会覆盖当前数据库行，并且恢复期间页面会断连
          </label>
          <Button onClick={start} tone="accent" disabled={!confirmed || busy !== null}>
            {busy === 'start'
              ? '正在启动…'
              : state.phase === 'failed'
                ? '以同一份包重试恢复'
                : '开始恢复'}
          </Button>
        </div>
      )}

      {state?.phase === 'complete' && (
        <div className="flex flex-wrap items-center gap-2 border-t border-[var(--line)] px-4 py-2">
          <span className="text-[11px]">
            {state.message || '数据和工作负载已恢复。凭证不在包内，请重新注入。'}
          </span>
          <Button tone="accent" onClick={openLlmSetup}>配置 LLM API Key</Button>
          <Button onClick={openCredentials}>配置 GitHub / Gitee 凭证</Button>
        </div>
      )}

      {readError && (
        <p className="px-4 py-1 text-[11px]" style={{ color: 'var(--warn)' }}>
          {readError}。恢复期间网关被缩容时这是正常现象；页面会继续重试。
        </p>
      )}
      {message && (
        <p
          className="px-4 py-1 text-[11px]"
          style={{ color: message.ok ? 'var(--paper-dim)' : 'var(--warn)' }}
        >
          {message.text}
        </p>
      )}
      <p className="px-4 pb-2 text-[11px] text-[var(--muted)]">
        备份包不含 LLM API Key、GitHub/Gitee 凭证或任何内部密钥。恢复只写回数据和实例身份；
        内部密钥由安装路径重建，外部凭证在恢复完成后经现有管理入口重新注入。
      </p>
    </section>
  );
}

/**
 * 设置：模型、上网后备、评估集、界面。
 *
 * 模型那一格只读不写——写入走向导，因为保存时服务端要拿这把钥匙做一次真实
 * 探测；在这里做一个「改 base_url 的输入框」会绕开那次探测，存下一条从没
 * 连通过的配置。
 *
 * 上网后备那一格同理：这里只读回「有哪几条、哪条缺钥匙」，写走向导。多一层
 * 理由——钥匙在网关保存时写进带外 Secret，读面永远不回明文；在这一页塞输入框
 * 会让人以为填了就等于生效，而真正的生效判据是新 Pod 读回来的那份池变了。
 */
export function SettingsView() {
  const { llm, overlays, signOut, username, clientRef } = useServices();
  const { openLlmSetup, openWebSearch, openCredentials } = overlays;
  const storedDatasets = useEvalDatasetsStore();
  const reloadDatasets = () => clientRef.current?.requestProjection('eval_datasets');
  useEffect(() => {
    reloadDatasets();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clientRef]);
  const datasets = {
    error: null as string | null,
    data: storedDatasets.page,
    loading: storedDatasets.page === null,
    refresh: reloadDatasets,
    what: '评估集（同源派生投影）',
    at: storedDatasets.at,
    pollMs: 0,
  };
  const quota = useResource('额度', getQuotaUsage, 60_000);
  const searchFallback = useResource('上网后备', getSearchFallback, 60_000);
  const contribution = useResource('代码平台', getContributionStatus, 60_000);
  // 额度跟着花销走：一轮话、一次运行结束就是又花了一笔。评估集只在有人增删时才变
  // ——那是 eval 前缀下的一次写。后备池同理：保存是 admin 前缀下的一次写，之后
  // 网关自己滚动，读回来才是新的那一份。三件事都不是任务状态，不该被任务帧拖着重读。
  useKindTickedRefresh(
    ['usage', resourceKey('quota'), resourceKey('eval'), resourceKey('admin')],
    [datasets.refresh, quota.refresh, searchFallback.refresh, contribution.refresh]
  );
  const sidebarVisible = useShell((s) => s.sidebarVisible);
  const toggleSidebar = useShell((s) => s.toggleSidebar);
  const panelOpen = useShell((s) => s.panelOpen);
  const togglePanel = useShell((s) => s.togglePanel);
  const theme = useTheme((s) => s.theme);
  const setTheme = useTheme((s) => s.setTheme);

  const status = llm.status;
  const backend = status?.backends?.[0];

  const pool = searchFallback.data?.upstreams ?? [];
  const fromLlm = searchFallback.data?.from_llm ?? [];
  const poolWithKey = pool.filter((u) => u.has_key).length;
  // 顺序不是服务端的一条字段，它就是数组下标——数组的顺序就是被问的顺序。
  const poolRows = pool.map((u, i) => ({ ...u, order: i + 1 }));

  const contrib = contribution.data;
  const identity = contrib?.git_identity;
  // 身份的三个状态各有各的下一步：ready 是终点，pending 是「密钥在、登记没确认」，
  // absent 是还没连过。合成一句「已配置/未配置」会把中间那个状态读成终点。
  const identityLabel =
    identity === undefined
      ? '…'
      : identity.state === 'ready'
        ? '已就绪'
        : identity.state === 'pending'
          ? '未确认'
          : identity.state === 'unknown'
            ? '读不到'
            : '没有密钥';

  // 一个平台一行。读的是服务端按平台各给的那一份，不是把自己拼出来的
  // `provider` 反推另一家：两家都连上时 `provider` 只报得下其中一个。
  const platforms = [
    {
      id: 'github',
      label: 'GitHub',
      connected: contrib?.github?.configured ?? false,
      channel: contrib?.device_flow_available ? '设备码 · 粘贴令牌' : '粘贴令牌',
    },
    {
      id: 'gitee',
      label: 'Gitee',
      connected: contrib?.gitee?.configured ?? false,
      // 三态：`null` 是「网关这一刻没答」，不是「没配授权码通道」。这一行说的是
      // 可走的通道，读不到时写明读不到，不要替用户把一条可能存在的路删掉。
      channel:
        contrib?.gitee_oauth_available === null
          ? '授权码（状态读不到）· 粘贴令牌'
          : contrib?.gitee_oauth_available
            ? '授权码 · 粘贴令牌'
            : '粘贴令牌',
    },
  ];

  return (
    <ViewFrame
      title="设置"
      meta={status ? (status.configured ? '模型已配置' : '模型未配置') : '正在读模型状态'}
      actions={<Button onClick={llm.refresh}>重读</Button>}
    >
      <section className="border-b border-[var(--line)]">
        <header className="flex items-center gap-3 px-4 py-2">
          <h2 className="text-[12px]">模型上游</h2>
          <span className="text-[11px] text-[var(--muted)]">
            保存时服务端会按双协议各探测一次，探测失败会如实写回来
          </span>
          <div className="ml-auto">
            <Button tone="accent" onClick={openLlmSetup}>
              {status?.configured ? '修改配置' : '配置模型'}
            </Button>
          </div>
        </header>
        {llm.loading && !status ? (
          <Loading what="模型状态" />
        ) : !status ? (
          <Empty>读不到模型状态。这一格空着，不代表没有配置。</Empty>
        ) : (
          <>
            <Readings
              from={{ what: llm.what, at: llm.at }}
              source="GET /api/v1/llm/status"
              caveat="这一格是网关问自己登记表得到的那一份：它说「配了没有、钥匙在不在」，不说「上游通不通」——通不通要真发一次请求才知道。"
            >
            <div className="flex flex-wrap py-2">
              <Reading
                label="已配置上游"
                value={status.backends.filter((b) => b.enabled).length}
                tone={status.configured ? 'ok' : 'danger'}
              />
              <Reading label="共登记" value={status.backends.length} />
            </div>
            </Readings>
            {backend ? (
              <Table
                columns={[
                  { key: 'provider', title: '线路', width: '160px', render: (b) => (
                    <span className="mono text-[11px]">{b.provider}</span>
                  ) },
                  { key: 'base', title: '上游', render: (b) => (
                    <span className="mono text-[11px] text-[var(--paper-dim)]">{b.base_url}</span>
                  ) },
                  { key: 'model', title: '模型', width: '200px', render: (b) => (
                    <span className="mono text-[11px]">{b.model}</span>
                  ) },
                  { key: 'style', title: '协议', width: '110px', render: (b) => b.api_style },
                  { key: 'enabled', title: '启用', width: '80px', render: (b) => (
                    <span style={{ color: b.enabled ? 'var(--ok)' : 'var(--muted)' }}>
                      {b.enabled ? '是' : '否'}
                    </span>
                  ) },
                  { key: 'key', title: '钥匙', width: '90px', render: (b) => (
                    <span style={{ color: b.has_key ? 'var(--ok)' : 'var(--warn)' }}>
                      {b.has_key ? '有' : '缺'}
                    </span>
                  ) },
                ]}
                rows={status.backends}
                rowKey={(b) => `${b.provider}|${b.base_url}|${b.model}`}
              />
            ) : (
              <Empty>还没登记任何上游。点右上角「配置模型」开始。</Empty>
            )}
            <p className="px-4 py-2 text-[11px] text-[var(--muted)]">
              这里的名字与地址只来自网关自己的登记表；真钥匙在网关的库里，这一页读不到它。
            </p>
          </>
        )}
      </section>

      <section className="border-b border-[var(--line)]">
        <header className="flex items-center gap-3 px-4 py-2">
          <h2 className="text-[12px]">上网检索与抓取</h2>
          <span className="text-[11px] text-[var(--muted)]">
            本机两层先答，答不上才按下面这个顺序问第三方，全答不上才用现网 LLM 自带的工具
          </span>
          <div className="ml-auto">
            <Button tone="accent" onClick={openWebSearch}>
              {pool.length > 0 ? '修改后备' : '配置后备'}
            </Button>
          </div>
        </header>
        {searchFallback.error ? (
          <ReadError what="上网后备" error={searchFallback.error} onRetry={searchFallback.refresh} />
        ) : !searchFallback.data ? (
          <Loading what="上网后备" />
        ) : (
          <>
            <Readings
              from={{ what: searchFallback.what, at: searchFallback.at }}
              source="GET /api/v1/admin/search-fallback"
              caveat="这一格说「配了哪几条、哪条有钥匙」，不说「上游通不通」——通不通要真发一次检索才知道，读它的是 web_search 自己。"
            >
              <div className="flex flex-wrap py-2">
                <Reading label="第三方后备" value={pool.length} />
                <Reading
                  label="已配钥匙"
                  value={poolWithKey}
                  tone={pool.length === 0 ? 'plain' : poolWithKey === pool.length ? 'ok' : 'warn'}
                />
                <Reading
                  label="现网 LLM 自带工具"
                  value={fromLlm.length}
                  tone={fromLlm.length > 0 ? 'ok' : 'plain'}
                  note="跟着现网 LLM 一起轮换，不在这里配"
                />
              </div>
            </Readings>
            {pool.length > 0 ? (
              <Table
                columns={[
                  { key: 'order', title: '顺序', width: '56px', render: (u) => (
                    <span className="mono text-[11px]">{u.order}</span>
                  ) },
                  { key: 'id', title: '名字', width: '140px', render: (u) => (
                    <span className="mono text-[11px]">{u.id}</span>
                  ) },
                  { key: 'base', title: '地址', render: (u) => (
                    <span className="mono text-[11px] text-[var(--paper-dim)]">{u.base_url}</span>
                  ) },
                  { key: 'capability', title: '用途', width: '110px', render: (u) => capabilityLabel(u.capability) },
                  { key: 'key', title: '钥匙', width: '90px', render: (u) => (
                    <span style={{ color: u.has_key ? 'var(--ok)' : 'var(--warn)' }}>
                      {u.has_key ? '有' : '缺'}
                    </span>
                  ) },
                ]}
                rows={poolRows}
                rowKey={(u) => `${u.order}|${u.id}|${u.base_url}`}
              />
            ) : (
              <Empty>
                还没有第三方后备：本机 SearXNG / crawl4ai 答不上时，这条路上没有别的东西可问。
                点右上角「配置后备」开始。
              </Empty>
            )}
            <p className="px-4 py-2 text-[11px] text-[var(--muted)]">
              顺序就是优先级，而且是一问一答的串行：上一条答出结果就不问下一条，所以后面的
              不会因为前面的存在而被白花额度。钥匙只写不读——保存时网关把它写进带外 Secret，
              这一页永远读不回明文；缺钥匙的那一条会被跳过，不会被当成「这家挂了」。
              {fromLlm.length === 0 && (
                <> 现网在用的 LLM 没有自带的上网工具面，所以最后一层现在也是空的。</>
              )}
            </p>
          </>
        )}
      </section>

      <section className="border-b border-[var(--line)]">
        <header className="flex items-center gap-3 px-4 py-2">
          <h2 className="text-[12px]">代码平台与凭据</h2>
          <span className="text-[11px] text-[var(--muted)]">
            GitHub / Gitee 的令牌与 SSH 身份；令牌只进安全网关，这一页读不回它
          </span>
          <div className="ml-auto">
            <Button tone="accent" onClick={openCredentials}>
              {contrib?.configured ? '管理连接' : '连接代码平台'}
            </Button>
          </div>
        </header>
        {contribution.error ? (
          <ReadError what="代码平台" error={contribution.error} onRetry={contribution.refresh} />
        ) : !contrib ? (
          <Loading what="代码平台" />
        ) : (
          <>
            <Readings
              from={{ what: contribution.what, at: contribution.at }}
              source="GET /api/v1/admin/contribution-status"
              caveat="这一格说「连上了没有、钥匙停在哪一步」，不说「平台通不通」——通不通要真发一次请求才知道。两个平台各给一行，一个连上一个没连上也照样看得出是哪一个。"
            >
              <div className="flex flex-wrap py-2">
                <Reading
                  label="SSH 身份"
                  value={identityLabel}
                  tone={
                    identity?.state === 'ready'
                      ? 'ok'
                      : identity?.state === 'pending'
                        ? 'warn'
                        : 'plain'
                  }
                />
                {/* `null` 是「问不到队列」，不是 0：那一格在没有读数时写下来，
                    而不是替所有者断言没有等他点头的变更。 */}
                <Reading
                  label="待提交变更"
                  value={contrib.pending_count ?? '读不到'}
                />
                <Reading label="回流策略" value={contrib.policy} />
              </div>
            </Readings>
            {/* 一行一个平台。以前这里只有一格「已连接平台」，两个平台只报得下其中一个：
                另一家连没连、能走哪条通道，在这一页上是看不出来的。 */}
            <Table
              columns={[
                { key: 'platform', title: '平台', width: '110px', render: (p) => (
                  <span className="mono text-[11px]">{p.label}</span>
                ) },
                { key: 'state', title: '连接', width: '110px', render: (p) => (
                  <span style={{ color: p.connected ? 'var(--ok)' : 'var(--muted)' }}>
                    {p.connected ? '已连接' : '未连接'}
                  </span>
                ) },
                { key: 'channel', title: '可走的通道', render: (p) => (
                  <span className="text-[11px] text-[var(--paper-dim)]">{p.channel}</span>
                ) },
              ]}
              rows={platforms}
              rowKey={(p) => p.id}
            />
            <p className="px-4 py-2 text-[11px] text-[var(--muted)]">
              令牌只写不读：保存时网关把它写进带外 Secret，这一页永远读不回明文。设备码与授权码
              两条通道要网关自己配好 OAuth 应用才可用，都不可用时用下面的粘贴令牌。
            </p>
            <PatRow
              onSaved={() => {
                contribution.refresh();
              }}
            />
            {identity?.fingerprint && (
              <p className="px-4 py-2 text-[11px] text-[var(--muted)]">
                公钥指纹 <span className="mono">{identity.fingerprint}</span>
              </p>
            )}
            {identity?.note && (
              <p className="px-4 py-2 text-[11px] text-[var(--warn)]">{identity.note}</p>
            )}
          </>
        )}
      </section>

      <section className="border-b border-[var(--line)]">
        <header className="flex items-center gap-3 px-4 py-2">
          <h2 className="text-[12px]">评估集</h2>
          <span className="text-[11px] text-[var(--muted)]">
            列的是磁盘上真的有的用例集；空列表是「一个都没有」，目录不在则单独说明
          </span>
        </header>
        {datasets.error ? (
          <ReadError what="评估集" error={datasets.error} onRetry={datasets.refresh} />
        ) : !datasets.data && datasets.loading ? (
          <Loading what="评估集" />
        ) : datasets.data && !datasets.data.present ? (
          <Empty>
            这个部署没有供给评估目录：<span className="mono">{datasets.data.dir}</span> 不存在。
          </Empty>
        ) : (datasets.data?.datasets ?? []).length === 0 ? (
          <Empty>评估目录里没有数据集。</Empty>
        ) : (
          <Table
            columns={[
              { key: 'name', title: '名称', width: '220px', render: (d) => d.name },
              { key: 'cases', title: '用例', width: '90px', render: (d) => (
                <span className="mono text-[11px]">
                  {d.case_count == null ? '未计' : d.case_count}
                </span>
              ) },
              { key: 'tags', title: '标签', width: '220px', render: (d) => (
                <span className="text-[11px] text-[var(--muted)]">{d.tags.join(', ') || '—'}</span>
              ) },
              { key: 'path', title: '路径', render: (d) => (
                <span className="mono text-[11px] text-[var(--muted)]">{d.path}</span>
              ) },
            ]}
            rows={datasets.data?.datasets ?? []}
            rowKey={(d) => d.path}
          />
        )}
        {(datasets.data?.datasets ?? []).some((d) => d.case_count != null) && (
          <BarList
            label="每个评估集有几个用例"
            note="按磁盘上实际存在的用例数（GET /api/v1/eval/datasets）；只列数得出来的那些——yaml 没有一行一个用例的约定，读不出来的文件也没有。用例多不等于覆盖广，覆盖看标签"
            rows={(datasets.data?.datasets ?? []).flatMap((d) =>
              d.case_count == null ? [] : [{ id: d.path, label: d.name, value: d.case_count }]
            ).sort((a, b) => b.value - a.value)}
          />
        )}
      </section>

      <BackupExportSection />
      <BackupRestoreSection />

      <section className="border-b border-[var(--line)]">
        <header className="flex items-center gap-3 px-4 py-2">
          <h2 className="text-[12px]">额度与用量</h2>
          <span className="text-[11px] text-[var(--muted)]">
            按账号算；按执行者拆开的 token 花销在观测页
          </span>
          <div className="ml-auto">
            <Button onClick={quota.refresh}>重读</Button>
          </div>
        </header>
        {quota.error ? (
          <ReadError what="额度" error={quota.error} onRetry={quota.refresh} />
        ) : !quota.data ? (
          <Loading what="额度" />
        ) : (
          <Readings
            from={quota}
            source="GET /api/v1/quota/usage（配额管理这一侧的数）"
            caveat="这三格是配额管理自己的计数器，与观测页那本逐调用的账不是同一套数；本部署里没有记账方推进它们，所以它们读作 0 不代表没人用。"
          >
          <div className="flex flex-wrap py-2">
            <Reading label="今天已用" value={quota.data.used_today.toLocaleString()} />
            <Reading
              label="剩余额度"
              value={quota.data.remaining === null ? '不限（没有人声明过上限）' : quota.data.remaining.toLocaleString()}
            />
            <Reading
              label="额度总量"
              value={quota.data.total_quota === null ? '不限（没有人声明过上限）' : quota.data.total_quota.toLocaleString()}
            />
            <Reading label="账号" value={<span className="mono text-[13px]">{quota.data.user_id}</span>} />
          </div>
          </Readings>
        )}
        <p className="px-4 pb-2 text-[11px] text-[var(--muted)]">
          这三格是配额管理这一侧的计数器，与观测页按执行者统计的 token 花销是两套数：后者由网关
          逐调用记账，前者要靠记账方推进——本部署里那一层已经撤掉，所以这三格会一直读作 0。
          真要判断花了多少，看观测页的 Token 面。
        </p>
      </section>

      <QuotaLimitsPanel />

      <TaskBudgetPanel />

      <section className="border-b border-[var(--line)]">
        <header className="flex items-center gap-3 px-4 py-2">
          <h2 className="text-[12px]">配色主题</h2>
          <span className="text-[11px] text-[var(--muted)]">
            只影响这台浏览器，不写回服务端；命令面板里搜主题名也能换
          </span>
        </header>
        <ThemePicker themes={THEMES} active={theme} onPick={setTheme} />
      </section>

      <section className="border-b border-[var(--line)]">
        <header className="px-4 py-2">
          <h2 className="text-[12px]">界面</h2>
        </header>
        <div className="flex flex-wrap gap-x-8 gap-y-2 px-4 pb-3 text-[12px]">
          <label className="flex items-center gap-2">
            <input type="checkbox" checked={sidebarVisible} onChange={toggleSidebar} />
            侧栏
          </label>
          <label className="flex items-center gap-2">
            <input type="checkbox" checked={panelOpen} onChange={togglePanel} />
            底部面板
          </label>
        </div>
        <table className="grid-table">
          <tbody>
            {[
              ['⌘K', '命令面板'],
              ['⌘P', '打开一页'],
              ['⌘B', '收起 / 展开侧栏'],
              ['⌘J', '收起 / 展开底部面板'],
              ['esc', '关闭浮层'],
            ].map(([keys, what]) => (
              <tr key={keys}>
                <td className="mono w-24 text-[11px] text-[var(--paper-dim)]">{keys}</td>
                <td className="text-[12px] text-[var(--paper-dim)]">{what}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>

      <section className="flex items-center gap-3 px-4 py-3 text-[12px]">
        <span className="text-[var(--paper-dim)]">当前用户 {username ?? '—'}</span>
        <Button onClick={signOut}>退出登录</Button>
      </section>
    </ViewFrame>
  );
}
