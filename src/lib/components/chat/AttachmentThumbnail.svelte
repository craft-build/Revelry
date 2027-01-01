<script lang="ts">
	import { Dialog as DialogPrimitive } from 'bits-ui';
	import { X } from '@lucide/svelte';
	import { cn, resolveFileUrl } from '$lib/utils';

	interface Props {
		/** Absolute path of the stored file (Rust `Attachment.path`). */
		path: string;
		/** Shown as alt text and in the lightbox title. */
		filename?: string | null;
		class?: string;
		/** When set, shows a remove button overlay and no lightbox. */
		onremove?: () => void;
		/** Disable the remove button (e.g. while streaming). */
		disabled?: boolean;
	}

	let { path, filename = null, class: className, onremove, disabled = false }: Props = $props();

	let src = $derived(resolveFileUrl(path));
	let failed = $state(false);
	$effect(() => {
		void path;
		failed = false;
	});

	let label = $derived(filename ?? 'Attached image');
	let removable = $derived(onremove !== undefined);
</script>

{#snippet image(imgClass: string)}
	<img
		src={src}
		alt={label}
		class={imgClass}
		draggable="false"
		onerror={() => (failed = true)}
	/>
{/snippet}

{#if removable}
	<div class={cn('group/attachment relative', className)}>
		{#if src && !failed}
			{@render image(
				'max-h-40 max-w-[18rem] rounded-(--radius-md) border border-(--color-border) object-cover'
			)}
		{:else}
			<div
				class="flex h-24 w-24 items-center justify-center rounded-(--radius-md) border border-(--color-border) bg-(--color-surface-elevated) px-2 text-center text-xs text-(--color-muted)"
				title="Image unavailable"
			>
				{label}
			</div>
		{/if}
		<button
			type="button"
			onclick={onremove}
			{disabled}
			class="absolute -right-1.5 -top-1.5 inline-flex size-5 items-center justify-center rounded-full border border-(--color-border-strong) bg-(--color-surface-elevated) text-(--color-muted) shadow-(--shadow-md) transition-colors hover:bg-(--color-surface-hover) hover:text-(--color-foreground) focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--color-accent-vivid) disabled:pointer-events-none disabled:opacity-50"
			aria-label={`Remove ${label}`}
		>
			<X class="size-3" />
		</button>
	</div>
{:else if src && !failed}
	<DialogPrimitive.Root>
		<DialogPrimitive.Trigger
			class={cn(
				'cursor-zoom-in overflow-hidden rounded-(--radius-md) outline-none transition-shadow hover:ring-2 hover:ring-(--color-accent-vivid)/50 focus-visible:ring-2 focus-visible:ring-(--color-accent-vivid)',
				className
			)}
			aria-label={`View ${label}`}
		>
			{@render image(
				'max-h-40 max-w-[18rem] rounded-(--radius-md) border border-(--color-border) object-cover'
			)}
		</DialogPrimitive.Trigger>

		<DialogPrimitive.Portal>
			<DialogPrimitive.Overlay
				class="fixed inset-0 z-50 bg-black/80 backdrop-blur-sm data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:animate-in data-[state=open]:fade-in-0"
			/>
			<DialogPrimitive.Content
				class="fixed left-1/2 top-1/2 z-50 -translate-x-1/2 -translate-y-1/2 outline-none data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=closed]:zoom-out-95 data-[state=open]:animate-in data-[state=open]:fade-in-0 data-[state=open]:zoom-in-95"
			>
				<DialogPrimitive.Title class="sr-only">{label}</DialogPrimitive.Title>
				<DialogPrimitive.Description class="sr-only">Full-size attachment</DialogPrimitive.Description>

				<div class="relative">
					{@render image('max-h-[88vh] max-w-[92vw] rounded-(--radius-xl) object-contain shadow-2xl')}
					<DialogPrimitive.Close
						class="absolute right-2 top-2 inline-flex size-8 items-center justify-center rounded-full bg-black/50 text-white backdrop-blur transition-colors hover:bg-black/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-(--color-accent-vivid)"
						aria-label="Close"
					>
						<X class="size-4" />
					</DialogPrimitive.Close>
				</div>
			</DialogPrimitive.Content>
		</DialogPrimitive.Portal>
	</DialogPrimitive.Root>
{:else}
	<div
		class={cn(
			'flex h-24 items-center justify-center rounded-(--radius-md) border border-(--color-border) bg-(--color-surface-elevated) px-3 text-xs text-(--color-muted)',
			className
		)}
		title="Image unavailable"
	>
		{label}
	</div>
{/if}
