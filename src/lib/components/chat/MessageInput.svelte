<script lang="ts">
	import { ArrowUp, ImagePlus, Square } from '@lucide/svelte';
	import { open } from '@tauri-apps/plugin-dialog';
	import { getCurrentWebview } from '@tauri-apps/api/webview';
	import { app } from '$lib/stores/app.svelte';
	import { toasts } from '$lib/stores/toasts.svelte';
	import { Tooltip } from '$lib/components/ui';
	import * as api from '$lib/data/api';
	import type { MessageAttachment } from '$lib/types';
	import LorebookDetailPanel from './LorebookDetailPanel.svelte';
	import PersonaSwitcher from './PersonaSwitcher.svelte';
	import ProviderModelSelector from './ProviderModelSelector.svelte';
	import AttachmentThumbnail from './AttachmentThumbnail.svelte';

	interface Props {
		onsend?: (text: string, attachments: MessageAttachment[]) => void;
		oncancel?: () => void;
	}

	let { onsend, oncancel }: Props = $props();

	let text = $state('');
	let textarea: HTMLTextAreaElement | undefined = $state();

	// Images the user attached but hasn't sent yet. Files are already copied
	// into the app data dir by `upload_attachment`; a removed or unsent one is
	// deleted again so nothing accumulates on disk.
	let pending = $state<MessageAttachment[]>([]);
	let uploading = $state(false);
	let drag_over = $state(false);

	const IMAGE_EXTENSIONS = ['png', 'jpg', 'jpeg', 'webp', 'gif'];

	// Touch keyboards have no Shift+Enter: there Enter starts a new line and
	// the send button sends. Ctrl/Cmd+Enter still sends from a hardware keyboard.
	const coarsePointer =
		typeof window !== 'undefined' && window.matchMedia('(pointer: coarse)').matches;

	let usedContext = $derived(app.context_budget?.tokensUsed ?? 0);
	let contextLimit = $derived(app.effective_context_limit);
	let contextPct = $derived(
		contextLimit > 0 ? Math.min(100, (usedContext / contextLimit) * 100) : 0,
	);

	let vision = $derived(app.active_vision_capability);
	let canAttach = $derived(vision && !app.is_generating && !uploading);
	let canSend = $derived((text.trim().length > 0 || pending.length > 0) && !app.is_generating && !uploading);
	let visionHint = $derived(
		`${app.active_model_entry?.name ?? 'This model'} doesn't accept images · enable Vision under Settings → Providers`,
	);

	/** Returns the semantic color token for the meter fill based on utilization. */
	let barColor = $derived.by(() => {
		if (contextPct > 95) return 'bg-(--color-destructive)';
		if (contextPct >= 80) return 'bg-(--color-warning)';
		return 'bg-(--color-success)';
	});

	function isImage(path: string): boolean {
		const ext = path.split('.').pop()?.toLowerCase() ?? '';
		return IMAGE_EXTENSIONS.includes(ext);
	}

	async function uploadMany(paths: string[]): Promise<void> {
		uploading = true;
		try {
			for (const path of paths) {
				try {
					const attachment = await api.uploadAttachment(path);
					pending = [...pending, attachment];
				} catch (error) {
					console.error('uploadAttachment failed:', error);
					toasts.show(typeof error === 'string' ? error : String(error), 'error');
				}
			}
		} finally {
			uploading = false;
		}
	}

	async function pickImages() {
		if (!canAttach) return;
		const selected = await open({
			multiple: true,
			directory: false,
			filters: [{ name: 'Image', extensions: IMAGE_EXTENSIONS }],
		});
		const paths = Array.isArray(selected) ? selected : selected ? [selected] : [];
		await uploadMany(paths);
	}

	async function removePending(attachment: MessageAttachment) {
		pending = pending.filter((a) => a.id !== attachment.id);
		try {
			await api.deleteAttachment(attachment.path);
		} catch (error) {
			// The file is already gone from the composer; a stray copy on disk
			// is harmless, so this is logged rather than surfaced.
			console.warn('deleteAttachment failed:', error);
		}
	}

	function handleSubmit() {
		const trimmed = text.trim();
		if (!trimmed && pending.length === 0) return;
		if (app.is_generating || uploading) return;
		// Hand the pending list over: the message now owns these files.
		onsend?.(trimmed, pending);
		text = '';
		pending = [];
		// Reset auto-grow
		if (textarea) textarea.style.height = 'auto';
	}

	function handleKey(e: KeyboardEvent) {
		// An IME commit reports Enter too; it must not send the message.
		if (e.isComposing) return;
		// Ctrl/Cmd+Enter — send
		if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
			e.preventDefault();
			handleSubmit();
		}
		// Plain Enter without shift — send (chat convention), unless a soft
		// keyboard owns the key.
		if (e.key === 'Enter' && !e.shiftKey && !e.metaKey && !e.ctrlKey && !coarsePointer) {
			e.preventDefault();
			handleSubmit();
		}
	}

	function autogrow() {
		if (!textarea) return;
		textarea.style.height = 'auto';
		textarea.style.height = `${Math.min(textarea.scrollHeight, 240)}px`;
	}

	// Tauri intercepts native file drops (HTML5 `ondrop` never fires); the
	// drag-drop event is the only signal. The unlisten function resolves
	// asynchronously, so cleanup checks a disposed flag instead.
	$effect(() => {
		let disposed = false;
		let unlisten: (() => void) | undefined;
		if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) return;

		getCurrentWebview()
			.onDragDropEvent(({ payload }) => {
				if (payload.type === 'enter') {
					drag_over = true;
				} else if (payload.type === 'leave') {
					drag_over = false;
				} else if (payload.type === 'drop' && payload.paths.length > 0) {
					drag_over = false;
					const images = payload.paths.filter(isImage);
					if (images.length > 0) {
						if (!vision) {
							toasts.show(visionHint, 'error');
							return;
						}
						void uploadMany(images);
					}
				}
			})
			.then((fn) => {
				if (disposed) fn();
				else unlisten = fn;
			})
			.catch((error) => console.warn('onDragDropEvent failed:', error));

		return () => {
			disposed = true;
			unlisten?.();
		};
	});
</script>

<!-- Floating composer: an xl-radius elevated card carrying persona + model
     chips and a mini context meter, with the hint line beneath. -->
<div class="px-6 pb-[18px]">
	<!-- AdwClamp equivalent: max width on wide screens -->
	<div class="mx-auto max-w-[80ch]">
		<!-- Lorebook detail panel (expandable) -->
		<div class="px-1.5 pb-2">
			<LorebookDetailPanel />
		</div>

		<div
			class="relative rounded-(--radius-xl) border bg-(--color-surface-elevated) shadow-lg transition-[box-shadow,border-color] duration-150 focus-within:border-(--color-accent)/60 focus-within:shadow-[var(--shadow-lg),var(--shadow-glow)] {drag_over
				? 'border-(--color-accent) shadow-[var(--shadow-lg),var(--shadow-glow)]'
				: 'border-(--color-border-strong)'}"
		>
			{#if drag_over}
				<div
					class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-(--radius-xl) bg-(--color-surface)/80 backdrop-blur-[4px]"
				>
					<span class="flex items-center gap-2 text-sm text-(--color-accent-vivid)">
						<ImagePlus class="size-4" />
						Drop images to attach
					</span>
				</div>
			{/if}

			{#if pending.length > 0}
				<div class="flex flex-wrap gap-2 px-4 pt-3.5">
					{#each pending as attachment (attachment.id)}
						<AttachmentThumbnail
							path={attachment.path}
							filename={attachment.filename}
							onremove={() => removePending(attachment)}
							disabled={app.is_generating || uploading}
						/>
					{/each}
				</div>
			{/if}

			<textarea
				bind:this={textarea}
				bind:value={text}
				oninput={autogrow}
				onkeydown={handleKey}
				enterkeyhint={coarsePointer ? 'enter' : 'send'}
				placeholder={`Message ${app.active_character?.name ?? 'character'}…`}
				rows="1"
				disabled={app.is_generating}
				class="block w-full resize-none bg-transparent px-4 pt-3.5 pb-1.5 text-[15px] leading-[1.6] text-(--color-foreground) placeholder:text-(--color-subtle) focus:outline-none disabled:opacity-50"
			></textarea>

			<div class="flex items-center gap-1.5 pt-1.5 pr-2 pb-2 pl-2.5">
				<PersonaSwitcher />
				<ProviderModelSelector />

				<div class="flex-1"></div>

				<!-- Attach images. Hidden tooltip explains a disabled state
				     caused by the active model rather than a transient one. -->
				{#if !vision}
					<Tooltip text={visionHint}>
						<span class="inline-flex">
							<button
								type="button"
								disabled
								class="inline-flex size-8 shrink-0 cursor-not-allowed items-center justify-center rounded-(--radius-md) text-(--color-subtle) opacity-60"
								aria-label="Attach images"
							>
								<ImagePlus class="size-4" />
							</button>
						</span>
					</Tooltip>
				{:else}
					<button
						type="button"
						onclick={pickImages}
						disabled={!canAttach}
						class="inline-flex size-8 shrink-0 items-center justify-center rounded-(--radius-md) text-(--color-muted) transition-colors hover:bg-(--color-surface-hover) hover:text-(--color-foreground) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--color-accent-vivid) disabled:pointer-events-none disabled:opacity-45 pointer-coarse:size-10"
						aria-label="Attach images"
						title="Attach images"
					>
						<ImagePlus class="size-4" />
					</button>
				{/if}

				<!-- Mini context meter -->
				<Tooltip
					text={`${usedContext.toLocaleString()} / ${contextLimit.toLocaleString()} tokens in context`}
				>
					<span class="flex items-center gap-2 px-1.5 font-mono text-[10px] text-(--color-subtle)">
						<span>{(usedContext / 1000).toFixed(1)}k</span>
						<span class="block h-1 w-14 overflow-hidden rounded-full bg-(--color-surface-input)">
							<span
								class="block h-full {barColor} transition-[width,background-color] duration-300"
								style:width="{Math.max(contextPct, 2)}%"
							></span>
						</span>
					</span>
				</Tooltip>

				{#if app.is_generating}
					<button
						type="button"
						onclick={() => oncancel?.()}
						class="inline-flex size-[34px] shrink-0 items-center justify-center rounded-(--radius-md) bg-(--color-destructive) text-white transition-colors hover:bg-(--color-destructive)/90"
						aria-label="Stop generation"
					>
						<Square class="size-3.5" fill="currentColor" />
					</button>
				{:else}
					<button
						type="button"
						onclick={handleSubmit}
						disabled={!canSend}
						class="inline-flex size-[34px] shrink-0 items-center justify-center rounded-(--radius-md) bg-(--color-accent) text-(--color-accent-fg) transition-[background-color,transform] duration-150 hover:bg-(--color-accent-hover) active:scale-[0.98] active:bg-(--color-accent-active) disabled:cursor-not-allowed disabled:opacity-45 pointer-coarse:size-10"
						aria-label="Send"
					>
						<ArrowUp class="size-4" />
					</button>
				{/if}
			</div>
		</div>

		<div class="mt-2 text-center text-[10px] tracking-wider text-(--color-subtle) uppercase">
			{#if coarsePointer}
				Enter for a new line · the send button sends ·
			{:else}
				Enter to send · Shift+Enter for newline ·
			{/if}
			<code class="font-mono text-[10px] normal-case">/steer</code> to instruct
			{#if vision}· drop or attach images{/if}
		</div>
	</div>
</div>
