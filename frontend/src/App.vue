<script setup>
import { ref, onMounted, onUnmounted } from 'vue';
import NavBar from './components/NavBar.vue';
import AppCard from './components/AppCard.vue';
import SettingsForm from './components/SettingsForm.vue';
import ThemeToggle from './components/ThemeToggle.vue';

const API_URL = '/api/apps';
const apps = ref([]);
const showSettings = ref(false);
const editingId = ref(null);
const editForm = ref({ name: '', url: '', icon: '' });
//const newApp = ref({ name: '', url: '', icon: '' });
const newApp = ref({ name: '', url: '', icon: '', sort_order: 0 });
// Drag-and-drop state
const draggedIndex = ref(null);
const dragOverIndex = ref(null);
const isDragging = ref(false);

let socket = null;
let reconnectTimer = null;

// const connectWebSocket = () => {
//   const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
//   const wsUrl = `${protocol}//${window.location.hostname}:10000/ws`;
const connectWebSocket = () => {
  const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  const wsUrl = `${protocol}//${window.location.host}/ws`;
  socket = new WebSocket(wsUrl);

  socket.onmessage = (event) => {
    try {
      const updates = JSON.parse(event.data);
      updates.forEach(update => {
        const app = apps.value.find(a => a.id === update.id);
        if (app) {
          app.status = update.status;
        }
      });
    } catch (err) {
      console.error("Error parsing WebSocket update:", err);
    }
  };

  socket.onclose = () => {
    reconnectTimer = setTimeout(connectWebSocket, 3000);
  };

  socket.onerror = (err) => {
    console.error("WebSocket Error:", err);
  };
};

const fetchApps = async () => {
  try {
    const res = await fetch(API_URL);
    apps.value = await res.json();
  } catch (err) {
    console.error("Failed to fetch apps:", err);
  }
};

const persistOrder = async () => {
  try {
    await fetch(`${API_URL}/reorder`, {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ ids: apps.value.map(a => a.id) })
    });
  } catch (err) {
    console.error("Failed to save app order:", err);
  }
};

const onDragStart = (index, event) => {
  draggedIndex.value = index;
  isDragging.value = true;
  if (event.dataTransfer) {
    event.dataTransfer.effectAllowed = 'move';
    event.dataTransfer.setData('text/plain', String(index));
  }
};

const onDragOver = (index, event) => {
  event.preventDefault();
  dragOverIndex.value = index;
};

const onDrop = async (targetIndex, event) => {
  event.preventDefault();
  const fromIndex = draggedIndex.value;
  draggedIndex.value = null;
  dragOverIndex.value = null;

  if (fromIndex === null || fromIndex === targetIndex) {
    setTimeout(() => { isDragging.value = false; }, 50);
    return;
  }

  const reordered = [...apps.value];
  const [moved] = reordered.splice(fromIndex, 1);
  reordered.splice(targetIndex, 0, moved);
  apps.value = reordered;

  await persistOrder();
  setTimeout(() => { isDragging.value = false; }, 50);
};

const onDragEnd = () => {
  draggedIndex.value = null;
  dragOverIndex.value = null;
  setTimeout(() => { isDragging.value = false; }, 50);
};


const addApp = async (payloadFromForm) => {
  const candidate =
    payloadFromForm && typeof payloadFromForm.name === 'string'
      ? payloadFromForm
      : newApp.value;

  if (!candidate.name || !candidate.url) return;

  try {
    const res = await fetch(API_URL, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        name: candidate.name.trim(),
        url: candidate.url.trim(),
        icon: (candidate.icon || '').trim(),
        sort_order: apps.value.length,
      }),
    });

    if (!res.ok) {
      console.error("Failed to add app, status:", res.status);
      return;
    }

    const saved = await res.json();
    saved.status = saved.status || 'checking';
    apps.value.push(saved);

    newApp.value = { name: '', url: '', icon: '', sort_order: 0 };
  } catch (err) {
    console.error("Failed to add app:", err);
  }
};

const deleteApp = async (id) => {
  if (!confirm("Remove this shortcut?")) return;
  apps.value = apps.value.filter(a => a.id !== id);
  try {
    await fetch(`${API_URL}/${id}`, { method: 'DELETE' });
  } catch (err) {
    console.error("Failed to delete app:", err);
  }
};

const startEdit = (app) => {
  editingId.value = app.id;
  editForm.value = { ...app };
};

const saveEdit = async (formData) => {
  try {
    const res = await fetch(`${API_URL}/${editingId.value}`, {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(formData)
    });
    const updated = await res.json();
    const index = apps.value.findIndex(a => a.id === editingId.value);
    if (index !== -1) {
      apps.value[index] = { ...updated, status: 'checking' };
    }
    editingId.value = null;
  } catch (err) {
    console.error("Failed to save edit:", err);
  }
};

const handleVisibilityChange = () => {
  if (!document.hidden) {
    fetchApps();
    connectWebSocket();
  }
};

onMounted(async () => {
  await fetchApps();
  connectWebSocket();
  document.addEventListener('visibilitychange', handleVisibilityChange);
});

onUnmounted(() => {
  document.removeEventListener('visibilitychange', handleVisibilityChange);
  if (reconnectTimer) clearTimeout(reconnectTimer);
  if (socket) {
    socket.onclose = null;
    socket.close();
  }
});
</script>

<template>
  <div class="min-h-screen bg-slate-200 text-slate-900 dark:bg-[#0f172a] dark:text-slate-200 transition-colors duration-300">
    <NavBar :isSettings="showSettings" @toggle-settings="showSettings = !showSettings" @go-home="showSettings = false">
      <ThemeToggle />
    </NavBar>

    <main class="max-w-6xl mx-auto px-6 py-10">
      <div v-if="!showSettings" class="animate-in">
        <div class="grid grid-cols-2 md:grid-cols-3 lg:grid-cols-5 gap-3">
      <div
  v-for="(app, index) in apps"
  :key="app.id"
  draggable="true"
  @dragstart="onDragStart(index, $event)"
  @dragover="onDragOver(index, $event)"
  @drop="onDrop(index, $event)"
  @dragend="onDragEnd"
  :class="[
    'group relative h-full p-6 rounded-3xl border transition-all duration-300 bg-slate-50 dark:bg-slate-900/50',
    app.status === 'offline'
      ? 'border-red-500/30 opacity-50'
      : 'border-slate-700/50 hover:border-blue-500/50 hover:bg-slate-300/80 dark:hover:bg-slate-800/80 hover:-translate-y-1',
    dragOverIndex === index && draggedIndex !== index ? 'ring-2 ring-blue-400 scale-[1.02]' : ''
  ]"
>
  <span
    title="Drag to reorder"
    class="absolute top-3 left-3 z-10 px-1.5 py-0.5 rounded-md text-xs text-slate-400 hover:text-slate-200 bg-slate-200/70 dark:bg-slate-800/70 cursor-grab active:cursor-grabbing select-none"
  >
    ⋮⋮
  </span>
  <div :class="['w-full h-full flex items-center justify-center', isDragging ? 'pointer-events-none' : '']">
    <AppCard v-bind="app" />
  </div>
</div>

          <button
            @click="showSettings = true"
            class="p-6 border-2 border-dashed border-slate-800 rounded-3xl flex flex-col items-center justify-center text-slate-600 hover:text-blue-400 hover:border-blue-400/50 transition-colors"
          >
            <span class="text-4xl mb-1">+</span>
            <span class="text-xs font-bold uppercase tracking-widest">New App</span>
          </button>
        </div>
      </div>

      <SettingsForm
        v-else
        :apps="apps"
        :newApp="newApp"
        :editingId="editingId"
        :editForm="editForm"
        @add="addApp"
        @edit="startEdit"
        @save="saveEdit"
        @cancel="editingId = null"
        @delete="deleteApp"
      />
    </main>
  </div>
</template>
