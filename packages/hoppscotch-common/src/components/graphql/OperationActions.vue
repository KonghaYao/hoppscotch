<template>
  <NshSurface
    v-if="operation || subscribed || allowSave"
    region="query"
    class="h-8 shrink-0"
    :style="{ width }"
    :model="{
      kind: 'query',
      icons: { run, stop, save },
      primary: t('request.run'),
      alternate: t('request.stop'),
      operation: operationLabel,
      pending: subscribed,
      save: saveLabel,
      modifier: getSpecialKey(),
    }"
    @action="onAction"
  />
</template>

<script setup lang="ts">
import { computed } from "vue"
import run from "~icons/lucide/play?raw"
import stop from "~icons/lucide/stop-circle?raw"
import save from "~icons/lucide/save?raw"
import type { OperationDefinitionNode } from "graphql"
import { useI18n } from "@composables/i18n"
import { getPlatformSpecialKey as getSpecialKey } from "~/helpers/platformutils"
import { socketDisconnect, subscriptionState } from "~/helpers/graphql/connection"
import NshSurface from "../../../../hoppscotch-nsh/host/NshSurface.vue"

const props = defineProps<{
  operation: OperationDefinitionNode | null
  allowSave?: boolean
}>()
const emit = defineEmits<{
  (e: "run", definition: OperationDefinitionNode): void
  (e: "save"): void
}>()
const t = useI18n()
const subscribed = computed(() => subscriptionState.value === "SUBSCRIBED")
const operationLabel = computed(() =>
  props.operation ? props.operation.name?.value ?? t("request.run") : ""
)
const saveLabel = computed(() => (props.allowSave ? t("request.save") : ""))

// Reserve the icon and label widths while the NSH surface is mounting.
const width = computed(() => {
  const label = subscribed.value ? t("request.stop") : operationLabel.value
  const buttonWidth = (text: string) =>
    text ? Math.min(256, 44 + Array.from(text).length * 9) : 0
  return `${buttonWidth(label) + buttonWidth(saveLabel.value)}px`
})

function onAction(action: string) {
  if (action === "save" && props.allowSave) emit("save")
  if (action === "stop" && subscribed.value) socketDisconnect()
  if (action === "run" && !subscribed.value && props.operation) {
    emit("run", props.operation)
  }
}
</script>
