<template>
  <div class="flex h-screen bg-gray-200 font-roboto" @keydown.esc="isOpen = false">
    <div
      v-if="isOpen"
      class="fixed inset-0 z-20 bg-primary opacity-50 md:hidden"
      @click="isOpen = false"
    />
    <aside
      :class="[
        isExpanded ? 'w-56' : 'w-16',
        isOpen ? 'translate-x-0' : '-translate-x-full',
      ]"
      :inert="!desktop && !isOpen"
      class="fixed inset-y-0 left-0 z-30 shrink-0 overflow-y-auto border-r border-divider bg-primary transition-transform duration-300 md:static md:translate-x-0"
    >
      <NshSurface
        class="h-full min-h-[320px] w-full"
        region="navigation"
        :model="navigation"
        @action="navigate"
      />
    </aside>

    <div class="flex-1 flex flex-col overflow-hidden">
      <AppHeader />
      <main class="flex-1 overflow-x-hidden overflow-y-auto bg-primary">
        <div class="px-8 py-6">
          <router-view />
        </div>
      </main>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { useMediaQuery } from '@vueuse/core';
import { useSidebar } from '~/composables/useSidebar';
import { useI18n } from '~/composables/i18n';
import NshSurface from '../../../hoppscotch-nsh/host/NshSurface.vue';
import dashboard from '~icons/lucide/layout-dashboard?raw';
import user from '~icons/lucide/user?raw';
import users from '~icons/lucide/users?raw';
import settings from '~icons/lucide/settings?raw';
import logoSource from '/logo.svg?raw';

const logo = 'data:image/svg+xml,' + encodeURIComponent(logoSource);

const t = useI18n();
const route = useRoute();
const router = useRouter();
const { isExpanded, isOpen } = useSidebar();
const desktop = useMediaQuery('(min-width: 768px)');

const paths = ['/dashboard', '/users', '/teams', '/settings'];
const navigation = computed(() => ({
  active: route.path,
  expanded: isExpanded.value,
  brand: t('app.name'),
  logo,
  paths,
  icons: [dashboard, user, users, settings],
  labels: [
    t('metrics.dashboard'),
    t('users.users'),
    t('teams.teams'),
    t('settings.settings'),
  ],
  hrefs: paths.map((path) => router.resolve(path).href),
}));

function navigate(path: string) {
  if (!paths.includes(path)) return;
  isOpen.value = false;
  void router.push(path);
}
</script>
