<template>
  <NshSurface
    region="dashboard"
    :model="dashboard"
    :style="{ height: dashboard.state === 'ready' ? height : '128px' }"
  />
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { useQuery } from '@urql/vue';
import { useMediaQuery } from '@vueuse/core';
import { MetricsDocument } from '../helpers/backend/graphql';
import { useI18n } from '../composables/i18n';
import user from '~icons/lucide/user?raw';
import users from '~icons/lucide/users?raw';
import requests from '~icons/lucide/line-chart?raw';
import collections from '~icons/lucide/folder-tree?raw';
import NshSurface from '../../../hoppscotch-nsh/host/NshSurface.vue';

const t = useI18n();
const { fetching, error, data } = useQuery({
  query: MetricsDocument,
  variables: {},
});

const wide = useMediaQuery('(min-width: 1024px)');
// Keep the page scroll on <main>, with a 28px heading and 40px block padding.
const height = computed(() => {
  const rows = wide.value ? 2 : 4;
  return `${28 + 80 + rows * 192 + (rows - 1) * 24}px`;
});

const dashboard = computed(() => {
  const metrics = data.value?.infra;
  return {
    title: t('metrics.dashboard'),
    empty: t('metrics.no_metrics'),
    wide: wide.value,
    state: fetching.value ? 'loading' : error.value || !metrics ? 'empty' : 'ready',
    icons: [user, users, requests, collections],
    labels: [
      t('metrics.total_users'),
      t('metrics.total_teams'),
      t('metrics.total_requests'),
      t('metrics.total_collections'),
    ],
    counts: metrics
      ? [
          metrics.usersCount,
          metrics.teamsCount,
          metrics.teamRequestsCount,
          metrics.teamCollectionsCount,
        ]
      : [],
  };
});
</script>
