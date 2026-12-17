<script lang="ts">
  import { AlertTriangle, Check, Copy, Download, ExternalLink, FolderOpen, Search, ShieldCheck } from 'lucide-svelte';
  import { bytes, mirrorCount, webSearchUrl, type EngineComponent } from './engine';
  import { tooltip } from './tooltip';

  let {
    component,
    root = '',
    locked = false,
    ondownload,
    onimport,
    onverify,
  }: {
    component: EngineComponent;
    root?: string;
    locked?: boolean;
    ondownload: (id: string) => void;
    onimport: (id: string, folder: boolean) => void;
    onverify?: () => void;
  } = $props();

  let copied = $state('');
  const files = $derived(component.manualFiles ?? []);
  const mirrors = $derived(mirrorCount(component));
  const isBrowser = $derived(component.id === 'browser');
  const isMultipart = $derived(files.some(f => /\.part-\d+$/i.test(f.label)));

  function hostOf(url: string): string {
    try {
      return new URL(url).host;
    } catch {
      return 'mirror';
    }
  }

  function fullDestination(targetPath: string): string {
    if (!root) return targetPath;
    const sep = root.includes('\\') ? '\\' : '/';
    const cleanRoot = root.replace(/[\\/]+$/, '');
    const cleanRel = targetPath.replace(/^[/\\]+/, '').replace(/\//g, sep);
    return `${cleanRoot}${sep}${cleanRel}`;
  }

  async function copyText(value: string) {
    try {
      await navigator.clipboard.writeText(value);
      copied = value;
      setTimeout(() => {
        if (copied === value) copied = '';
      }, 1800);
    } catch {
      // Clipboard unavailable in restricted WebView contexts; text remains selectable in <code>.
    }
  }
</script>

<div class="manual-guide" data-failed={component.downloadFailed ? 'true' : 'false'}>
  <div class="manual-guide-header">
    <AlertTriangle size={15} />
    <div>
      <strong>
        {#if component.downloadFailed}
          All {mirrors || 3} automatic mirrors failed for {component.label}
        {:else}
          Manual web download guide · {component.label}
        {/if}
      </strong>
      <p>
        {#if component.downloadFailed}
          You can download the missing file{files.length === 1 ? '' : 's'} directly in your web browser and import them into PoseSnap.
        {:else if !component.downloadable}
          Download from the official upstream page in your web browser, then import the verified file into PoseSnap.
        {:else}
          If automatic downloads are blocked by a firewall, proxy, or mirror outage, download the file{files.length === 1 ? '' : 's'} in your browser and import them here.
        {/if}
      </p>
    </div>
  </div>

  {#if component.mirrorErrors?.length}
    <details class="manual-errors">
      <summary>Mirror failure details ({component.mirrorErrors.length})</summary>
      <ul>
        {#each component.mirrorErrors as err}
          <li><code>{err}</code></li>
        {/each}
      </ul>
    </details>
  {/if}

  <div class="manual-guide-step">
    <span class="manual-step-badge">1</span>
    <div class="manual-step-body">
      <strong>Download the file{files.length === 1 ? '' : 's'} from the web</strong>
      <div class="manual-source-links">
        {#if component.source}
          <a href={component.source} target="_blank" rel="noreferrer">
            Official model page <ExternalLink size={12} />
          </a>
        {/if}
        <a href={webSearchUrl(component, files[0])} target="_blank" rel="noreferrer">
          Search web <Search size={12} />
        </a>
      </div>

      {#if files.length}
        <div class="manual-file-list">
          {#each files as file}
            <div class="manual-file-row">
              <div class="manual-file-meta">
                <code>{file.label}</code>
                <small>{bytes(file.size)}</small>
              </div>
              {#if file.urls.length}
                <div class="manual-mirror-links">
                  {#each file.urls as url, idx}
                    <a
                      class="manual-mirror-pill"
                      href={url}
                      target="_blank"
                      rel="noreferrer"
                      use:tooltip={`Mirror ${idx + 1}: ${url}`}
                    >
                      Mirror {idx + 1} · {hostOf(url)} <ExternalLink size={11} />
                    </a>
                  {/each}
                </div>
              {/if}
              <details class="manual-sha">
                <summary>Expected SHA-256</summary>
                <code>{file.sha256}</code>
              </details>
            </div>
          {/each}
        </div>
      {/if}
    </div>
  </div>

  <div class="manual-guide-step">
    <span class="manual-step-badge">2</span>
    <div class="manual-step-body">
      <strong>Install into PoseSnap</strong>
      {#if isBrowser}
        <p>Close PoseSnap, launch <code>PoseSnap.exe --engine-setup</code>, paste your downloaded folder or archive path, and click <strong>Import from disk</strong>.</p>
      {:else if isMultipart}
        <p>For multi-part runtime packs, either import an already extracted folder from another PoseSnap copy using <strong>Import folder</strong>, or combine the downloaded <code>.part-*</code> files in order into a single <code>.zip</code> and choose <strong>Import file</strong>.</p>
      {:else}
        <p><strong>Recommended:</strong> Click <strong>Import file</strong> (single file) or <strong>Import folder</strong> (folder containing all downloaded files). PoseSnap verifies the SHA-256 checksum and places files automatically.</p>
      {/if}

      {#if !isBrowser}
        <div class="manual-guide-actions">
          {#if files.length === 1 || component.installedBytes < 4e9}
            <button class="secondary" disabled={locked} onclick={() => onimport(component.id, false)}>
              <FolderOpen size={13} /> Import file
            </button>
          {/if}
          <button class="secondary" disabled={locked} onclick={() => onimport(component.id, true)}>
            <FolderOpen size={13} /> Import folder
          </button>
          {#if component.downloadable}
            <button class="secondary" disabled={locked} onclick={() => ondownload(component.id)}>
              <Download size={13} /> Retry automatic download
            </button>
          {/if}
          {#if onverify}
            <button class="text-button" disabled={locked} onclick={onverify}>
              <ShieldCheck size={13} /> Verify all
            </button>
          {/if}
        </div>
      {/if}

      <p class="manual-place-note">Or place the file{files.length === 1 ? '' : 's'} manually inside your portable PoseSnap folder and click <strong>Verify all</strong>:</p>
      {#each component.locations.length ? component.locations : files.map(f => fullDestination(f.targetPath)) as dest}
        <div class="manual-path-row">
          <code use:tooltip={dest}>{dest}</code>
          <button class="text-button" type="button" onclick={() => void copyText(dest)} use:tooltip={'Copy destination path'}>
            {#if copied === dest}<Check size={12} /> Copied{:else}<Copy size={12} /> Copy{/if}
          </button>
        </div>
      {/each}
    </div>
  </div>
</div>
