<script lang="ts">
  import type {
    ArchivedLogSlice,
    KanbanCardData,
    KanbanColumnId,
    ProjectClassification,
    WorkflowScene
  } from '@gateway/ui';
  import { Button, Input, Select, Textarea } from '@gateway/ui/primitives';
  import { Drawer, Modal } from '@gateway/ui/layout';
  import { ArchivedLogViewer } from '@gateway/ui/agentic';
  import type { CreateKanbanCardPayload, ResolveBlockPayload } from '../lib/api.js';

  interface Props {
    createModalOpen: boolean;
    askModalOpen: boolean;
    askTargetCard: KanbanCardData | null;
    logDrawerOpen: boolean;
    activeBlobId: string;
    logSlice: ArchivedLogSlice | null;
    logLoading: boolean;
    logError: string | null;
    oncreatecard: (payload: CreateKanbanCardPayload) => Promise<boolean>;
    onresolveask: (cardId: string, payload: ResolveBlockPayload) => Promise<boolean>;
    onopenblob: (blobId: string, startLine?: number, endLine?: number) => Promise<void>;
    onfetchblobslice: (blobId: string, startLine?: number, endLine?: number) => Promise<void>;
  }

  let {
    createModalOpen = $bindable(false),
    askModalOpen = $bindable(false),
    askTargetCard = $bindable<KanbanCardData | null>(null),
    logDrawerOpen = $bindable(false),
    activeBlobId = $bindable(''),
    logSlice,
    logLoading,
    logError,
    oncreatecard,
    onresolveask,
    onopenblob,
    onfetchblobslice
  }: Props = $props();

  // Create Card Modal form state
  let createTitle = $state('');
  let createDescription = $state('');
  let createScene = $state<WorkflowScene>('refactor');
  let createClassification = $state<ProjectClassification>('internal_L2');
  let createDependsOn = $state('');
  let createOriginFamily = $state('');
  let createSubmitting = $state(false);

  // Resolve Ask Blocker Modal form state
  let askSelectedChoice = $state('');
  let askFreeform = $state('');
  let askTargetColumn = $state<KanbanColumnId>('ready');
  let askSubmitting = $state(false);

  // ArchivedLogViewer Drawer input state
  let blobInput = $state('');

  $effect(() => {
    if (askModalOpen && askTargetCard) {
      askSelectedChoice = askTargetCard.ask_blocker?.choices[0]?.id ?? '';
      askFreeform = '';
      askTargetColumn = 'ready';
    }
  });

  $effect(() => {
    if (activeBlobId) {
      blobInput = activeBlobId;
    }
  });

  async function handleCreateSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!createTitle.trim()) return;
    createSubmitting = true;
    try {
      const deps = createDependsOn
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      const ok = await oncreatecard({
        title: createTitle.trim(),
        description: createDescription.trim(),
        scene: createScene,
        classification: createClassification,
        depends_on: deps,
        origin_model_family: createOriginFamily.trim() || undefined
      });
      if (ok) {
        createModalOpen = false;
        createTitle = '';
        createDescription = '';
        createDependsOn = '';
        createOriginFamily = '';
      }
    } finally {
      createSubmitting = false;
    }
  }

  async function handleResolveSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!askTargetCard) return;
    askSubmitting = true;
    try {
      const ok = await onresolveask(askTargetCard.id, {
        selected_choice_id: askSelectedChoice || undefined,
        freeform_answer: askFreeform.trim() || undefined,
        target_column: askTargetColumn
      });
      if (ok) {
        askModalOpen = false;
        askTargetCard = null;
      }
    } finally {
      askSubmitting = false;
    }
  }
</script>

<Modal bind:open={createModalOpen} title="Create Thin Kanban Card" size="md">
  <form id="create-card-form" class="space-y-3" onsubmit={handleCreateSubmit}>
    <label class="block space-y-1 text-[0.8125rem]">
      <span class="font-medium text-base-800 dark:text-base-200">Title</span>
      <Input bind:value={createTitle} placeholder="Implement cross-platform tool lowering" required />
    </label>

    <label class="block space-y-1 text-[0.8125rem]">
      <span class="font-medium text-base-800 dark:text-base-200">Description</span>
      <Textarea bind:value={createDescription} placeholder="Scope, invariants, and acceptance notes" />
    </label>

    <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Workflow Scene</span>
        <Select
          bind:value={createScene}
          class="w-full"
          options={[
            { value: 'ask', label: 'ask (read-only)' },
            { value: 'tutor', label: 'tutor (Socratic)' },
            { value: 'refactor', label: 'refactor (scoped write)' },
            { value: 'review', label: 'review (heterogeneous)' },
            { value: 'migration', label: 'migration (scoped write)' }
          ]}
        />
      </label>

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Classification</span>
        <Select
          bind:value={createClassification}
          class="w-full"
          options={[
            { value: 'public_L1', label: 'public_L1' },
            { value: 'internal_L2', label: 'internal_L2' },
            { value: 'secret_L3', label: 'secret_L3' }
          ]}
        />
      </label>
    </div>

    <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Depends On (comma IDs)</span>
        <Input bind:value={createDependsOn} placeholder="card-1, card-2" />
      </label>

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Origin Model Family</span>
        <Input bind:value={createOriginFamily} placeholder="deepseek / qwen" />
      </label>
    </div>
  </form>

  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={() => (createModalOpen = false)}>Cancel</Button>
    <Button
      type="submit"
      form="create-card-form"
      variant="primary"
      size="sm"
      loading={createSubmitting}
    >
      Create Card
    </Button>
  {/snippet}
</Modal>

<Modal
  bind:open={askModalOpen}
  title={askTargetCard ? `Resolve Ask: ${askTargetCard.title}` : 'Resolve Ask Blocker'}
  size="md"
>
  {#if askTargetCard?.ask_blocker}
    <form id="resolve-ask-form" class="space-y-3" onsubmit={handleResolveSubmit}>
      <div class="rounded-xl border border-amber-500/30 bg-amber-500/10 p-3 text-[0.8125rem]">
        <div class="font-medium text-amber-800 dark:text-amber-200">
          {askTargetCard.ask_blocker.question}
        </div>
        {#if askTargetCard.ask_blocker.reason}
          <p class="mt-1 text-[0.75rem] text-base-600 dark:text-base-300 m-0">
            {askTargetCard.ask_blocker.reason}
          </p>
        {/if}
      </div>

      {#if askTargetCard.ask_blocker.choices.length > 0}
        <fieldset class="space-y-2 border-0 p-0 m-0">
          <legend class="text-[0.8125rem] font-medium text-base-800 dark:text-base-200 mb-1">
            Select Decision
          </legend>
          {#each askTargetCard.ask_blocker.choices as choice (choice.id)}
            <label
              class={`flex items-start gap-2 rounded-xl border p-2.5 text-[0.8125rem] cursor-pointer transition-colors ${
                askSelectedChoice === choice.id
                  ? 'border-blue-500 bg-blue-500/10'
                  : 'border-base-200 dark:border-base-850'
              }`}
            >
              <input
                type="radio"
                name="ask-choice"
                value={choice.id}
                checked={askSelectedChoice === choice.id}
                onchange={() => (askSelectedChoice = choice.id)}
                class="mt-0.5"
              />
              <div>
                <div class="font-medium text-base-950 dark:text-base-0">{choice.label}</div>
                {#if choice.description}
                  <div class="text-[0.75rem] text-base-500">{choice.description}</div>
                {/if}
              </div>
            </label>
          {/each}
        </fieldset>
      {/if}

      {#if askTargetCard.ask_blocker.allow_freeform !== false}
        <label class="block space-y-1 text-[0.8125rem]">
          <span class="font-medium text-base-800 dark:text-base-200">Freeform Guidance</span>
          <Textarea
            bind:value={askFreeform}
            placeholder="Optional operator guidance or override notes"
          />
        </label>
      {/if}

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">Target Column</span>
        <Select
          bind:value={askTargetColumn}
          class="w-full"
          options={[
            { value: 'ready', label: 'ready' },
            { value: 'human_gate', label: 'human_gate' },
            { value: 'done', label: 'done' }
          ]}
        />
      </label>
    </form>
  {/if}

  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={() => (askModalOpen = false)}>Cancel</Button>
    <Button
      type="submit"
      form="resolve-ask-form"
      variant="primary"
      size="sm"
      loading={askSubmitting}
    >
      Submit Resolution
    </Button>
  {/snippet}
</Modal>

<Drawer
  bind:open={logDrawerOpen}
  title="Archived Log Viewer"
  subtitle={activeBlobId || 'Tool Output Folding inspection'}
  widthClass="max-w-3xl"
>
  <div class="space-y-4">
    <form
      class="flex flex-wrap items-end gap-2"
      onsubmit={(e) => {
        e.preventDefault();
        void onopenblob(blobInput, 1, 200);
      }}
    >
      <label class="flex-1 min-w-[14rem] space-y-1 text-[0.75rem] text-base-500">
        <span>Blob ID</span>
        <Input
          compact
          bind:value={blobInput}
          placeholder="blob_12345678"
          class="font-mono"
          aria-label="Blob ID"
        />
      </label>
      <Button size="sm" type="submit" variant="primary">Fetch Blob</Button>
    </form>

    <ArchivedLogViewer
      slice={logSlice}
      loading={logLoading}
      error={logError}
      onpage={(start, end) => void onfetchblobslice(activeBlobId, start, end)}
    />
  </div>
</Drawer>
