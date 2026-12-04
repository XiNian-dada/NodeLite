<script setup lang="ts">
defineProps<{ state: 'ok' | 'error' | 'info' | null; text: string }>();
</script>

<template>
  <p
    v-if="(state && text) || text"
    class="settings-message"
    :class="state ?? 'info'"
    data-test="settings-message"
    :role="state === 'error' ? 'alert' : 'status'"
  >
    {{ text }}
  </p>
</template>

<style scoped>
.settings-message {
  margin: 8px 0 0;
  font-size: 13px;
}
.settings-message.ok {
  color: var(--accent-green);
}
.settings-message.info {
  color: var(--text-muted);
}
.settings-message.error {
  color: var(--accent-red);
}
</style>
