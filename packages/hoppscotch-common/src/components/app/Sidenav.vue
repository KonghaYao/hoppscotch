<template>
  <NshSurface
    region="navigation"
    :class="mobile ? 'w-full' : 'h-full'"
    :style="mobile
      ? { height: expanded ? '4.2rem' : '2.9rem' }
      : { width: expanded ? '5rem' : '3rem', minHeight: expanded ? '272px' : '192px' }"
    :model="navigation"
    @action="navigate"
  />
</template>

<script setup lang="ts">
import { computed } from "vue"
import { useRoute, useRouter } from "vue-router"
import IconRest from "~icons/lucide/link-2?raw"
import IconGraphql from "~icons/hopp/graphql?raw"
import IconRealtime from "~icons/lucide/globe?raw"
import IconSettings from "~icons/lucide/settings?raw"
import { useSetting } from "@composables/settings"
import { useI18n } from "@composables/i18n"
import NshSurface from "../../../../hoppscotch-nsh/host/NshSurface.vue"

const props = defineProps<{ mobile?: boolean }>()
const t = useI18n()
const router = useRouter()
const route = useRoute()
const expanded = useSetting("EXPAND_NAVIGATION")

const paths = ["/", "/graphql", "/realtime", "/settings"]
const navigation = computed(() => ({
  active: route.path,
  expanded: expanded.value,
  mobile: props.mobile,
  paths,
  hrefs: paths.map((path) => router.resolve(path).href),
  icons: [IconRest, IconGraphql, IconRealtime, IconSettings],
  labels: [
    t("navigation.rest"),
    t("navigation.graphql"),
    t("navigation.realtime"),
    t("navigation.settings"),
  ],
}))

function navigate(path: string) {
  if (paths.includes(path)) void router.push(path)
}
</script>
