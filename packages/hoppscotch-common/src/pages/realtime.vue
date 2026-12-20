<template>
  <div class="flex min-w-0 flex-1 flex-col">
    <NshSurface
      class="sticky top-0 z-10 h-[var(--sidebar-primary-sticky-fold)] shrink-0 border-b border-divider"
      region="realtime"
      :model="navigation"
      @action="navigate"
    />
    <div class="flex min-h-0 flex-1">
      <RouterView />
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, watch } from "vue"
import { RouterView, useRoute, useRouter } from "vue-router"
import { usePageHead } from "~/composables/head"
import { useI18n } from "~/composables/i18n"
import IconWebsocket from "~icons/hopp/websocket?raw"
import IconSocketio from "~icons/hopp/socketio?raw"
import IconMqtt from "~icons/hopp/mqtt?raw"
import IconSse from "~icons/lucide/satellite-dish?raw"
import NshSurface from "../../../hoppscotch-nsh/host/NshSurface.vue"

const t = useI18n()
const router = useRouter()
const route = useRoute()
const paths = ["/realtime/websocket", "/realtime/sse", "/realtime/socketio", "/realtime/mqtt"]
const navigation = computed(() => ({
  active: route.path,
  paths,
  hrefs: paths.map((path) => router.resolve(path).href),
  icons: [IconWebsocket, IconSse, IconSocketio, IconMqtt],
  labels: [t("tab.websocket"), t("tab.sse"), t("tab.socketio"), t("tab.mqtt")],
}))

usePageHead({
  title: computed(() => navigation.value.labels[paths.indexOf(route.path)] ?? t("tab.websocket")),
})

function navigate(path: string) {
  if (paths.includes(path)) void router.push(path)
}

watch(
  () => route.name,
  (name) => {
    if (name === "realtime") void router.replace(paths[0])
  },
  { immediate: true }
)
</script>
