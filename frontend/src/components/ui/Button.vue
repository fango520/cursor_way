<script setup>
defineProps({
  variant: {
    type: String,
    default: "default",
    validator: (v) => ["default", "primary", "warning", "text"].includes(v),
  },
});
</script>

<template>
  <button
    v-if="variant === 'text'"
    type="button"
    class="shrink-0 cursor-pointer whitespace-nowrap text-[11px] leading-[16px] text-[var(--cw-text-muted)] transition-colors duration-150 hover:text-[var(--cw-accent)] active:text-[var(--cw-accent)]"
  >
    <slot />
  </button>
  <button
    v-else
    type="button"
    class="cw-button cursor-pointer"
    :class="{
      'cw-button-secondary': variant === 'default',
      'cw-button-primary': variant === 'primary',
      'cw-button-warning': variant === 'warning',
    }"
  >
    <slot />
  </button>
</template>
