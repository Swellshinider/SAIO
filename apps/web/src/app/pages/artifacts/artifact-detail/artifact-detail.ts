import { LiveAnnouncer } from '@angular/cdk/a11y';
import { NgTemplateOutlet } from '@angular/common';
import { Component, ResourceStatus, computed, inject, input, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { Artifact, ArtifactDetail as ArtifactRecord, Task, asApiError } from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';
import { diffLines, toLines } from '../artifact-diff';
import { ICONS, versionsOf } from '../artifact-view';

type ViewState = 'loading' | 'error' | 'notFound' | 'ready';
type Tab = 'structured' | 'markdown' | 'diff';
type Format = 'markdown' | 'structured';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

const TABS: readonly Tab[] = ['structured', 'markdown', 'diff'];

/** Characters of the hash shown in the header; the full value is in the title and the clipboard copy. */
const HASH_SHOWN = 'sha256:'.length + 16;

@Component({
  selector: 'saio-artifact-detail',
  imports: [NgTemplateOutlet, RouterLink, TranslocoPipe],
  templateUrl: './artifact-detail.html',
  styleUrl: './artifact-detail.scss',
})
export class ArtifactDetail {
  readonly projectId = input.required<string>();
  /** Bound from the run ID in the parent URL. */
  readonly id = input.required<string>();
  /** Bound from the route: the artifact version to show. */
  readonly artifactId = input.required<string>();
  /** Bound from the `tab`, `compare` and `format` query parameters. */
  readonly tab = input<string | undefined>();
  readonly compare = input<string | undefined>();
  readonly format = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly icons = ICONS;
  protected readonly tabs = TABS;

  private readonly scope = computed(() => ({ projectId: this.projectId(), id: this.id() }));
  protected readonly runPath = computed(() => ['/projects', this.projectId(), 'workflows', this.id()]);
  protected readonly artifactPath = computed(() => [...this.runPath(), 'artifacts']);
  private readonly source = resource({
    params: () => ({ ...this.scope(), artifactId: this.artifactId() }),
    loader: ({ params }) => this.api.getArtifact(params.projectId, params.id, params.artifactId),
  });
  private readonly list = resource({
    params: this.scope,
    loader: ({ params }) => this.api.listArtifacts(params.projectId, params.id),
  });
  private readonly tasks = resource({
    params: () => this.projectId(),
    loader: ({ params }) => this.api.listTasks(params),
  });
  private readonly sources = [this.source, this.list, this.tasks];

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) {
      return this.loadError()?.code === 'NOT_FOUND' ? 'notFound' : 'error';
    }
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  /** Only read when `state()` is `ready`. */
  protected readonly artifact = computed<ArtifactRecord>(() => this.source.value()!);

  private readonly all = computed<Artifact[]>(() => (this.list.hasValue() ? this.list.value() : []));
  private readonly taskList = computed<Task[]>(() => (this.tasks.hasValue() ? this.tasks.value() : []));

  /** Every version of this artifact, oldest first. */
  protected readonly versions = computed(() =>
    this.state() === 'ready' ? versionsOf(this.all(), this.artifact().lineage_id) : [],
  );
  protected readonly latest = computed(() => this.versions().at(-1)?.version);

  /** The artifacts this one was built from, newest version of each. */
  protected readonly sourceArtifacts = computed(() =>
    this.state() === 'ready'
      ? this.artifact()
          .provenance.source_artifact_ids.map((id) => this.all().find((a) => a.id === id))
          .filter((a): a is Artifact => a !== undefined)
      : [],
  );

  protected readonly task = computed(() => this.taskList().find((t) => t.id === this.artifact().task_id));

  protected readonly selectedTab = computed<Tab>(() => TABS.find((t) => t === this.tab()) ?? 'structured');
  protected readonly selectedFormat = computed<Format>(() => (this.format() === 'structured' ? 'structured' : 'markdown'));

  /** Versions the current one can be compared with. */
  protected readonly others = computed(() => this.versions().filter((v) => v.id !== this.artifactId()));

  /** The version compared against: the one asked for, else the previous one, else the first other. */
  protected readonly base = computed<Artifact | undefined>(() => {
    const others = this.others();
    const asked = others.find((v) => String(v.version) === this.compare());
    if (asked) return asked;
    const current = this.state() === 'ready' ? this.artifact().version : 0;
    return others.find((v) => v.version === current - 1) ?? others[0];
  });

  private readonly baseRecord = resource({
    params: () => {
      const base = this.selectedTab() === 'diff' ? this.base() : undefined;
      return base ? { ...this.scope(), artifactId: base.id } : undefined;
    },
    loader: ({ params }) => this.api.getArtifact(params.projectId, params.id, params.artifactId),
  });

  protected readonly structuredLines = computed(() => toLines(this.artifact().content));
  protected readonly markdownLines = computed(() => this.artifact().markdown.split('\n'));

  /** The diff, oldest version on the left. `null` until the other version has loaded. */
  protected readonly diff = computed(() => {
    const other = this.baseRecord.hasValue() ? this.baseRecord.value() : undefined;
    if (!other || other.id !== this.base()?.id) return null;
    const current = this.artifact();
    const [older, newer] = other.version < current.version ? [other, current] : [current, other];
    const lines = (a: ArtifactRecord) => (this.selectedFormat() === 'markdown' ? a.markdown.split('\n') : toLines(a.content));
    const rows = diffLines(lines(older), lines(newer));
    return {
      from: older.version,
      to: newer.version,
      rows,
      added: rows.filter((r) => r.kind === 'added').length,
      removed: rows.filter((r) => r.kind === 'removed').length,
      unchanged: rows.filter((r) => r.kind === 'same').length,
    };
  });

  protected readonly diffError = computed(() => (this.baseRecord.status() === 'error' ? asApiError(this.baseRecord.error()) : null));

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected dateTime(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(iso));
  }

  protected hashShown(hash: string): string {
    return hash.length > HASH_SHOWN ? `${hash.slice(0, HASH_SHOWN)}…` : hash;
  }

  protected selectTab(tab: Tab): void {
    this.navigate({ tab: tab === 'structured' ? null : tab });
  }

  /** Arrow keys move between tabs, as the tabs pattern expects. */
  protected moveTab(event: KeyboardEvent): void {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    event.preventDefault();
    const step = event.key === 'ArrowRight' ? 1 : TABS.length - 1;
    const next = TABS[(TABS.indexOf(this.selectedTab()) + step) % TABS.length];
    this.selectTab(next);
    queueMicrotask(() => document.getElementById(`artifact-tab-${next}`)?.focus());
  }

  protected selectVersion(id: string): void {
    // The version asked to compare with belongs to the previous one, so it is dropped.
    void this.router.navigate([...this.artifactPath(), id], { queryParams: { compare: null }, queryParamsHandling: 'merge' });
  }

  protected setCompare(version: string): void {
    this.navigate({ compare: version });
  }

  protected setFormat(format: string): void {
    this.navigate({ format: format === 'structured' ? 'structured' : null });
  }

  protected async copyHash(): Promise<void> {
    const hash = this.artifact().content_hash;
    try {
      await navigator.clipboard.writeText(hash);
      this.announcer.announce(this.transloco.translate('artifacts.detail.copied'));
    } catch {
      // Clipboard access can be blocked; the full hash stays selectable in the title.
      this.announcer.announce(this.transloco.translate('artifacts.detail.copyFailed'));
    }
  }

  protected download(kind: 'json' | 'md'): void {
    const a = this.artifact();
    const text = kind === 'json' ? JSON.stringify(a.content, null, 2) : a.markdown;
    const name = `${a.schema}-v${a.version}.${kind}`;
    const url = URL.createObjectURL(new Blob([text], { type: kind === 'json' ? 'application/json' : 'text/markdown' }));
    const link = document.createElement('a');
    link.href = url;
    link.download = name;
    link.click();
    URL.revokeObjectURL(url);
    this.announcer.announce(this.transloco.translate('artifacts.detail.exported', { name }));
  }

  private navigate(queryParams: Record<string, string | null>): void {
    void this.router.navigate([...this.artifactPath(), this.artifactId()], { queryParams, queryParamsHandling: 'merge' });
  }
}
