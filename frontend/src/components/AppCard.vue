<script setup>
import { computed } from 'vue';

const props = defineProps([
  'name',
  'url',
  'icon',
  'status',
  'latency_ms',
  'detail',
  'resolved_ip'
]);

const isImg = computed(() => {
  return props.icon && (props.icon.startsWith('http') || props.icon.startsWith('/'));
});

const formatUrl = (url) => {
  if (!url) return '';
  return url
    .replace('https://', '')
    .replace('http://', '')
    .replace(/\/$/, '');
};

const extractPort = (url) => {
  if (!url) return '';
  const cleaned = url.replace(/^https?:\/\//, '').split('/')[0];
  const match = cleaned.match(/:(\d+)$/);
  return match ? `:${match[1]}` : '';
};

const offlineTarget = computed(() => {
  if (!props.resolved_ip) return formatUrl(props.url);
  const port = extractPort(props.url);
  if (props.resolved_ip.includes(':') || !port) {
    return props.resolved_ip;
  }
  return `${props.resolved_ip}${port}`;
});

const tooltipText = computed(() => {
  const targetWithPort = offlineTarget.value;
  const ipPart = props.resolved_ip ? ` [${targetWithPort}]` : '';
  const base = `${props.name} (${props.url}${ipPart})`;
  if (props.status === 'offline') {
    return `${base} — Offline: ${props.detail || 'Unreachable'}`;
  }
  const ms = props.latency_ms != null ? `${props.latency_ms} ms` : 'online';
  return `${base} — ${ms}${props.detail ? ` (${props.detail})` : ''}`;
});
</script>
<template>
  <a
    :href="status === 'offline' ? '#' : url"
    :target="status === 'offline' ? '_self' : '_blank'"
    :title="tooltipText"
    :class="[
      'w-full h-full flex flex-col items-center justify-center text-center',
      status === 'offline' ? 'cursor-not-allowed' : 'cursor-pointer'
    ]"
  >
    <div class="flex flex-col items-center text-center space-y-4">
      <div
        class="relative w-20 h-20 flex items-center justify-center bg-slate-100 dark:bg-slate-900/50 rounded-2xl text-4xl shadow-inner transition-transform overflow-hidden p-2"
        :class="{ 'group-hover:scale-105': status !== 'offline' }"
      >
        <img v-if="isImg" :src="icon" class="w-full h-full object-contain" />
        <span v-else>{{ icon || '🌐' }}</span>

        <span
          class="absolute top-1 right-1 w-3 h-3 rounded-full border-2 border-slate-50 dark:border-slate-900"
          :class="status === 'offline' ? 'bg-red-500 animate-pulse' : 'bg-green-500'"
        ></span>
      </div>

      <div>
        <h3 class="font-bold text-lg text-slate-800 dark:text-amber-300 kelly-slab-regular">{{ name }}</h3>
        <template v-if="status === 'offline'">
          <p class="text-[9px] text-red-500 font-semibold uppercase tracking-wider mt-1">
            {{ detail || 'Offline' }}
          </p>
          <p class="text-[10px] font-mono text-red-400/90 mt-0.5 truncate w-40">
            {{ offlineTarget }}
          </p>
        </template>
        <template v-else>
          <p class="text-[10px] text-blue-900 dark:text-amber-50 uppercase tracking-[0.2em] mt-1 truncate w-40">
            {{ formatUrl(url) }}
          </p>
          <p v-if="latency_ms != null" class="text-[10px] font-mono text-emerald-600 dark:text-emerald-400 mt-0.5">
            {{ latency_ms }} ms
          </p>
        </template>
      </div>
    </div>
  </a>
</template>