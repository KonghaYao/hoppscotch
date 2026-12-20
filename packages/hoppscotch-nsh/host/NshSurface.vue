<template>
  <div ref="element" :data-nsh="region" :aria-busy="loading">
    <button v-if="failed" type="button" role="alert" @click="reload">
      Hoppscotch failed to load. Reload
    </button>
  </div>
</template>

<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from "vue"
import { mountRegion, type Region } from "./runtime"

const props = defineProps<{ region: Region; model: Record<string, unknown> }>()
const emit = defineEmits<{ action: [value: string] }>()
const element = ref<HTMLElement>()
const loading = ref(true)
const failed = ref(false)
const reload = () => location.reload()
let outlet: ReturnType<typeof mountRegion> | undefined

onMounted(async () => {
  outlet = mountRegion(props.region, {
    element: element.value!,
    model: props.model,
    action: value => emit("action", value),
  })
  try {
    await outlet.ready
  } catch (error) {
    console.error("Hoppscotch NSH region failed", props.region, error)
    failed.value = true
  } finally {
    loading.value = false
  }
})

watch(() => props.model, model => outlet?.set(model), { deep: true })
onBeforeUnmount(() => outlet?.release())
</script>
