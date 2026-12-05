<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->
<script lang="ts">
  // Test host: the workspace layout around one tab page, as the router mounts them.
  import type { Component } from "svelte";
  import Layout from "./+layout.svelte";

  let { Page }: { Page: Component } = $props();
</script>

<Layout><Page /></Layout>
