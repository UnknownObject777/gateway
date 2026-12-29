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
  import {
    buildLogViewerLabels,
    formatKanbanColumn,
    formatMessage,
    getCatalog,
    type ConsoleLocale
  } from '../lib/i18n/index.js';

  interface Props {
    createModalOpen: boolean;
    askModalOpen: boolean;
    askTargetCard: KanbanCardData | null;
    logDrawerOpen: boolean;
    activeBlobId: string;
    logSlice: ArchivedLogSlice | null;
    logLoading: boolean;
    logError: string | null;
    locale?: ConsoleLocale;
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
    locale = 'en',
    oncreatecard,
    onresolveask,
    onopenblob,
    onfetchblobslice
  }: Props = $props();

  const catalog = $derived(getCatalog(locale));
  const logViewerLabels = $derived(buildLogViewerLabels(locale));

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

<Modal
  bind:open={createModalOpen}
  title={catalog.dialogs.createModalTitle}
  labels={{ closeAriaLabel: catalog.dialogs.closeModalAriaLabel }}
  size="md"
>
  <form id="create-card-form" class="space-y-3" onsubmit={handleCreateSubmit}>
    <label class="block space-y-1 text-[0.8125rem]">
      <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.titleLabel}</span>
      <Input bind:value={createTitle} placeholder={catalog.dialogs.titlePlaceholder} required />
    </label>

    <label class="block space-y-1 text-[0.8125rem]">
      <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.descriptionLabel}</span>
      <Textarea bind:value={createDescription} placeholder={catalog.dialogs.descriptionPlaceholder} />
    </label>

    <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.sceneLabel}</span>
        <Select
          bind:value={createScene}
          class="w-full"
          options={[
            { value: 'ask', label: catalog.enums.workflowSceneOption.ask },
            { value: 'tutor', label: catalog.enums.workflowSceneOption.tutor },
            { value: 'refactor', label: catalog.enums.workflowSceneOption.refactor },
            { value: 'review', label: catalog.enums.workflowSceneOption.review },
            { value: 'migration', label: catalog.enums.workflowSceneOption.migration }
          ]}
        />
      </label>

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.classificationLabel}</span>
        <Select
          bind:value={createClassification}
          class="w-full"
          options={[
            { value: 'public_L1', label: catalog.enums.projectClassification.public_L1 },
            { value: 'internal_L2', label: catalog.enums.projectClassification.internal_L2 },
            { value: 'secret_L3', label: catalog.enums.projectClassification.secret_L3 }
          ]}
        />
      </label>
    </div>

    <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.dependsOnLabel}</span>
        <Input bind:value={createDependsOn} placeholder={catalog.dialogs.dependsOnPlaceholder} />
      </label>

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.originFamilyLabel}</span>
        <Input bind:value={createOriginFamily} placeholder={catalog.dialogs.originFamilyPlaceholder} />
      </label>
    </div>
  </form>

  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={() => (createModalOpen = false)}>
      {catalog.dialogs.cancel}
    </Button>
    <Button
      type="submit"
      form="create-card-form"
      variant="primary"
      size="sm"
      loading={createSubmitting}
    >
      {catalog.dialogs.createSubmit}
    </Button>
  {/snippet}
</Modal>

<Modal
  bind:open={askModalOpen}
  title={askTargetCard
    ? formatMessage(catalog.dialogs.resolveAskTitleTemplate, { title: askTargetCard.title })
    : catalog.dialogs.resolveAskFallbackTitle}
  labels={{ closeAriaLabel: catalog.dialogs.closeModalAriaLabel }}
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
            {catalog.dialogs.selectDecision}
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
          <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.freeformLabel}</span>
          <Textarea
            bind:value={askFreeform}
            placeholder={catalog.dialogs.freeformPlaceholder}
          />
        </label>
      {/if}

      <label class="block space-y-1 text-[0.8125rem]">
        <span class="font-medium text-base-800 dark:text-base-200">{catalog.dialogs.targetColumnLabel}</span>
        <Select
          bind:value={askTargetColumn}
          class="w-full"
          options={[
            { value: 'ready', label: formatKanbanColumn(locale, 'ready') },
            { value: 'human_gate', label: formatKanbanColumn(locale, 'human_gate') },
            { value: 'done', label: formatKanbanColumn(locale, 'done') }
          ]}
        />
      </label>
    </form>
  {/if}

  {#snippet footer()}
    <Button variant="secondary" size="sm" onclick={() => (askModalOpen = false)}>
      {catalog.dialogs.cancel}
    </Button>
    <Button
      type="submit"
      form="resolve-ask-form"
      variant="primary"
      size="sm"
      loading={askSubmitting}
    >
      {catalog.dialogs.submitResolution}
    </Button>
  {/snippet}
</Modal>

<Drawer
  bind:open={logDrawerOpen}
  title={catalog.dialogs.logDrawerTitle}
  subtitle={activeBlobId || catalog.dialogs.logDrawerDefaultSubtitle}
  labels={{ closeAriaLabel: catalog.dialogs.closeDrawerAriaLabel }}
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
        <span>{catalog.dialogs.blobIdLabel}</span>
        <Input
          compact
          bind:value={blobInput}
          placeholder={catalog.dialogs.blobIdPlaceholder}
          class="font-mono"
          aria-label={catalog.dialogs.blobIdLabel}
        />
      </label>
      <Button size="sm" type="submit" variant="primary">{catalog.dialogs.fetchBlob}</Button>
    </form>

    <ArchivedLogViewer
      slice={logSlice}
      loading={logLoading}
      error={logError}
      labels={logViewerLabels}
      onpage={(start, end) => void onfetchblobslice(activeBlobId, start, end)}
    />
  </div>
</Drawer>
