<script lang="ts">
	import { app } from '$lib/stores/app.svelte';
	import { Avatar, Button, Dialog, Textarea } from '$lib/components/ui';
	import { Brain, Sparkles } from '@lucide/svelte';
	import { cn } from '$lib/utils';

	/** Soft cap the backend asks the model to respect (prompt in ai/dream.rs). */
	const WORD_LIMIT = 400;

	let open = $derived(app.memory_dialog_character_id !== null);
	let character = $derived(
		app.characters.find((c) => c.id === app.memory_dialog_character_id),
	);
	let memory_enabled = $derived(app.cross_conversation_memory);

	let draft = $state('');
	let busy = $state<'save' | 'dream' | 'clear' | null>(null);
	let error = $state('');

	// Mirror the loaded note into the draft whenever a new character's note
	// arrives (dialog opened, or a reflect replaced it).
	$effect(() => {
		if (app.character_memory_for === app.memory_dialog_character_id) {
			draft = app.character_memory;
		}
	});

	let word_count = $derived(
		draft.trim() ? draft.trim().split(/\s+/).filter(Boolean).length : 0,
	);
	let over_limit = $derived(word_count > WORD_LIMIT);
	let dirty = $derived(draft !== app.character_memory);

	async function save(): Promise<void> {
		const id = app.memory_dialog_character_id;
		if (!id || busy) return;
		error = '';
		busy = 'save';
		try {
			await app.saveCharacterMemory(id, draft);
		} catch (err) {
			error = err instanceof Error ? err.message : String(err);
		} finally {
			busy = null;
		}
	}

	async function reflect(): Promise<void> {
		const id = app.memory_dialog_character_id;
		if (!id || busy) return;
		error = '';
		busy = 'dream';
		try {
			const note = await app.dreamCharacterMemory(id);
			draft = note;
		} catch (err) {
			error = err instanceof Error ? err.message : String(err);
		} finally {
			busy = null;
		}
	}

	async function clear(): Promise<void> {
		const id = app.memory_dialog_character_id;
		if (!id || busy) return;
		error = '';
		busy = 'clear';
		try {
			await app.saveCharacterMemory(id, '');
			draft = '';
		} catch (err) {
			error = err instanceof Error ? err.message : String(err);
		} finally {
			busy = null;
		}
	}

	function handleOpenChange(value: boolean) {
		if (!value) app.closeMemoryDialog();
	}
</script>

<Dialog
	{open}
	onopenchange={handleOpenChange}
	title={character ? `What ${character.name} remembers` : 'Character memory'}
	class="max-w-xl"
>
	{#if character}
		<div class="flex items-center gap-3">
			<Avatar name={character.name} src={character.avatar_path} size="md" />
			<p class="min-w-0 flex-1 text-sm leading-relaxed text-(--color-muted)">
				A single, durable memory of your conversations together, carried into every new
				chat. It refreshes on its own after story summaries update, or reflect now.
			</p>
		</div>

		{#if !memory_enabled}
			<p
				class="mt-4 rounded-(--radius-md) border border-(--color-border) bg-(--color-surface-input) px-3 py-2 text-xs text-(--color-muted)"
			>
				Cross-conversation memory is off in Settings · Memory &amp; embeddings, so this note
				is kept but not used in chats.
			</p>
		{/if}

		<div class="mt-4">
			<Textarea
				bind:value={draft}
				rows={10}
				placeholder="Nothing yet · start a few chats and let the story summaries build, or reflect now."
				class="min-h-56 resize-y leading-relaxed"
				disabled={busy !== null}
			/>
			<div class="mt-1.5 flex items-center justify-between text-[11px]">
				<span class={cn('font-mono', over_limit ? 'text-(--color-warning)' : 'text-(--color-subtle)')}>
					{word_count} / {WORD_LIMIT} words
				</span>
				{#if over_limit}
					<span class="text-(--color-warning)">Longer notes are truncated to fit the prompt</span>
				{/if}
			</div>
		</div>

		{#if error}
			<p class="mt-3 text-xs text-(--color-destructive)">{error}</p>
		{/if}

		<div class="mt-5 flex flex-wrap items-center justify-between gap-2">
			<Button
				variant="ghost"
				size="sm"
				onclick={clear}
				disabled={busy !== null || draft.trim() === ''}
			>
				Clear
			</Button>
			<div class="flex items-center gap-2">
				<Button
					variant="secondary"
					size="sm"
					onclick={reflect}
					disabled={busy !== null}
				>
					{#if busy === 'dream'}
						<span class="size-3.5 animate-spin rounded-full border-2 border-(--color-subtle) border-t-transparent"></span>
						Reflecting…
					{:else}
						<Sparkles class="size-3.5" />
						Reflect now
					{/if}
				</Button>
				<Button
					variant="primary"
					size="sm"
					onclick={save}
					disabled={busy !== null || !dirty}
				>
					<Brain class="size-3.5" />
					Save
				</Button>
			</div>
		</div>
	{/if}
</Dialog>
