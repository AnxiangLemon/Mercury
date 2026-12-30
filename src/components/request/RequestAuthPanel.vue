<template>
  <div class="tab-pane-inner request-auth-panel">
    <div class="request-auth-type-row">
      <span class="request-auth-label">Type</span>
      <el-select v-model="auth.type" size="small" class="request-auth-type-select">
        <el-option label="No Auth" value="none" />
        <el-option label="Bearer Token" value="bearer" />
        <el-option label="Basic Auth" value="basic" />
        <el-option label="API Key" value="apiKey" />
      </el-select>
    </div>
    <div v-if="auth.type === 'bearer'" class="request-auth-field">
      <span class="request-auth-label">Token</span>
      <el-input v-model="auth.token" size="small" placeholder="Supports {{var}}" />
    </div>
    <template v-else-if="auth.type === 'basic'">
      <div class="request-auth-field">
        <span class="request-auth-label">Username</span>
        <el-input v-model="auth.username" size="small" placeholder="Username" />
      </div>
      <div class="request-auth-field">
        <span class="request-auth-label">Password</span>
        <el-input v-model="auth.password" size="small" type="password" show-password placeholder="Password" />
      </div>
    </template>
    <template v-else-if="auth.type === 'apiKey'">
      <div class="request-auth-field">
        <span class="request-auth-label">Key</span>
        <el-input v-model="auth.key" size="small" placeholder="Header / Query name" />
      </div>
      <div class="request-auth-field">
        <span class="request-auth-label">Value</span>
        <el-input v-model="auth.value" size="small" placeholder="Supports {{var}}" />
      </div>
      <div class="request-auth-field">
        <span class="request-auth-label">Add to</span>
        <el-radio-group v-model="auth.keyIn" size="small">
          <el-radio-button value="header">Header</el-radio-button>
          <el-radio-button value="query">Query</el-radio-button>
        </el-radio-group>
      </div>
    </template>
    <p v-else class="request-auth-empty">This request does not use auth</p>
  </div>
</template>

<script setup>
import { computed } from 'vue'

const props = defineProps({ request: { type: Object, required: true } })
const auth = computed(() => props.request.auth)
</script>
