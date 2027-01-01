<script lang="ts">
	import { Input } from '$lib/components/ui';
	import { Brain, Eye, X } from '@lucide/svelte';
	import { cn } from '$lib/utils';
	import type { ModelThinking, ThinkingLevel } from '$lib/types';
	import { THINKING_EFFORTS, thinkingLabel } from '$lib/utils/thinking';

	interface Props {
		name?: string;
		contextWindowSize?: number | null;
		enabled?: boolean;
		/** Reported or user-set reasoning capability for this model. */
		thinking?: ModelThinking | null;
		/** Whether the model accepts image inputs; `null` when unknown. */
		vision?: boolean | null;
		removable?: boolean;
		class?: string;
		disabled?: boolean;
		onremove?: () => void;
		onupdatename?: (value: string) => void;
		onupdatecontextwindow?: (value: number | null) => void;
		onupdateenabled?: (value: boolean) => void;
		onupdatethinking?: (value: ModelThinking | null) => void;
		onupdatevision?: (value: boolean) => void;
	}

	let {
		name = '',
		contextWindowSize = null,
		enabled = true,
		thinking = null,
		vision = null,
		removable = true,
		class: className,
		disabled = false,
		onremove,
		onupdatename,
		onupdatecontextwindow,
		onupdateenabled,
		onupdatethinking,
		onupdatevision
	}: Props = $props();

	// Efforts offered when the listing doesn't report any; every provider accepts these.
	const MANUAL_EFFORTS: ThinkingLevel[] = ['low', 'medium', 'high'];

	const effort_options = $derived(
		(thinking?.efforts ?? []).filter((e) => THINKING_EFFORTS.includes(e)).length > 0
			? (thinking?.efforts ?? []).filter((e) => THINKING_EFFORTS.includes(e))
			: MANUAL_EFFORTS
	);

	function handleNameChange(e: Event) {
		const target = e.target as HTMLInputElement;
		onupdatename?.(target.value);
	}

	function handleContextWindowChange(e: Event) {
		const target = e.target as HTMLInputElement;
		const val = target.value ? Number(target.value) : null;
		onupdatecontextwindow?.(val);
	}

	function handleEnabledChange() {
		onupdateenabled?.(!enabled);
	}

	function handleVisionChange(e: Event) {
		onupdatevision?.((e.target as HTMLInputElement).checked);
	}

	/** "none" clears the capability — as an explicit "no reasoning" claim when one
	 *  was reported, so the models.dev catalog doesn't fill it back in; anything
	 *  else sets the model's default level and marks it reasoning-capable, keeping
	 *  any detected efforts. */
	function handleThinkingChange(e: Event) {
		const value = (e.target as HTMLSelectElement).value;
		if (value === '') {
			onupdatethinking?.(
				thinking
					? { supported: false, required: false, efforts: [], default: 'off' }
					: null
			);
			return;
		}
		const level = value as ThinkingLevel;
		onupdatethinking?.(
			thinking
				? {
						...thinking,
						supported: true,
						// A cleared claim carries no efforts; re-seed the common ladder.
						efforts: thinking.efforts.length > 0 ? thinking.efforts : [...MANUAL_EFFORTS],
						default: level
					}
				: { supported: true, required: false, efforts: [...MANUAL_EFFORTS], default: level }
		);
	}

	// A required-thinking model can't be off; show the level the resolver will send.
	// An explicit "no reasoning" claim reads as None, same as never set.
	const selected_level = $derived(
		!thinking
			? ''
			: !thinking.supported
				? ''
				: thinking.required && thinking.default === 'off'
					? 'adaptive'
					: thinking.default
	);
</script>

<div
	class={cn(
		'flex items-center gap-2 rounded-(--radius-md) border border-(--color-border) bg-(--color-surface) p-2',
		!enabled && 'opacity-50',
		className
	)}
>
	<Input
		value={name}
		onchange={handleNameChange}
		placeholder="e.g. gpt-4o-mini"
		disabled={disabled}
		class="min-w-0 flex-1 h-8 text-sm"
	/>

	<Input
		type="number"
		value={contextWindowSize != null ? String(contextWindowSize) : ''}
		onchange={handleContextWindowChange}
		placeholder="e.g. 128000"
		title="Context window (tokens)"
		disabled={disabled}
		class="h-8 w-28 text-sm"
	/>

	<label class="flex items-center gap-1 text-xs text-(--color-muted)" title="Reasoning">
		<Brain class="size-3.5 shrink-0" />
		<select
			value={selected_level}
			onchange={handleThinkingChange}
			disabled={disabled}
			aria-label="Reasoning"
			class="h-8 rounded-(--radius-sm) border border-(--color-border) bg-(--color-surface-input) px-1.5 text-xs text-(--color-foreground) outline-none focus:border-(--color-accent)"
		>
			<option value="">None</option>
			<option value="off" disabled={thinking?.required === true}>Off</option>
			<option value="adaptive" disabled={effort_options.length === 0}>Auto</option>
			{#each effort_options as level (level)}
				<option value={level}>{thinkingLabel(level)}</option>
			{/each}
		</select>
	</label>

	<label
		class="flex items-center gap-1 text-xs text-(--color-muted)"
		title="Accepts image inputs"
	>
		<Eye class="size-3.5 shrink-0" />
		<input
			type="checkbox"
			checked={vision === true}
			onchange={handleVisionChange}
			disabled={disabled}
			aria-label="Vision"
			class="size-3.5 rounded border-(--color-border) bg-(--color-surface-input) accent-(--color-accent)"
		/>
		Vision
	</label>

	<label class="flex items-center gap-1.5 text-xs text-(--color-muted)">
		<input
			type="checkbox"
			checked={enabled}
			onchange={handleEnabledChange}
			disabled={disabled}
			class="size-3.5 rounded border-(--color-border) bg-(--color-surface-input) accent-(--color-accent)"
		/>
		On
	</label>

	<button
		type="button"
		onclick={onremove}
		disabled={disabled || !removable}
		aria-label="Remove model"
		class={cn(
			'inline-flex size-7 items-center justify-center rounded-(--radius-sm) text-(--color-muted) transition-colors hover:bg-(--color-surface-hover) hover:text-(--color-foreground)',
			(!removable || disabled) && 'cursor-not-allowed opacity-30'
		)}
	>
		<X class="size-3.5" />
	</button>
</div>
