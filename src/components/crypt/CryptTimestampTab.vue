<template>
  <div class="crypt-body">
    <div class="tool-card tool-card-scroll timestamp-page">
      <div class="card-section">
        <div class="card-section-title">当前时间 <span class="timezone-label">{{ timezone }}</span></div>
        <div class="ts-now-grid">
          <div class="ts-field">
            <label>本地时间</label>
            <el-input :model-value="nowLocal" readonly class="ts-input-copy">
              <template #append>
                <button type="button" class="ts-append-copy" @click="copyValue(nowLocal)">复制</button>
              </template>
            </el-input>
          </div>
          <div class="ts-field">
            <label>秒 (s)</label>
            <el-input :model-value="nowSec" readonly class="ts-input-copy">
              <template #append>
                <button type="button" class="ts-append-copy" @click="copyValue(nowSec)">复制</button>
              </template>
            </el-input>
          </div>
          <div class="ts-field">
            <label>毫秒 (ms)</label>
            <el-input :model-value="nowMs" readonly class="ts-input-copy">
              <template #append>
                <button type="button" class="ts-append-copy" @click="copyValue(nowMs)">复制</button>
              </template>
            </el-input>
          </div>
        </div>
      </div>

      <div class="card-section ts-conversion">
        <div class="card-section-header">
          <span class="card-section-title">时间戳 → 日期</span>
          <div class="panel-header-right">
            <el-select v-model="tsUnit" size="small" style="width: 88px">
              <el-option label="秒" value="s" />
              <el-option label="毫秒" value="ms" />
            </el-select>
            <el-button size="small" class="btn-accent" @click="convertTsToDate">转换</el-button>
          </div>
        </div>
        <el-input v-model="tsInput" placeholder="输入时间戳，如 1716192000" clearable class="ts-input-row" />
        <el-input
          v-model="tsToDateResult"
          type="textarea"
          class="ts-result-textarea ts-ts2date-result"
          :rows="3"
          readonly
          resize="none"
          placeholder="转换结果"
        />
        <el-button size="small" text :disabled="!tsToDateResult" @click="copyValue(tsToDateResult)">复制结果</el-button>
      </div>

      <div class="card-section ts-conversion">
        <div class="card-section-header">
          <span class="card-section-title">日期 → 时间戳</span>
          <el-button size="small" class="btn-accent" @click="convertDateToTs">转换</el-button>
        </div>
        <el-input
          v-model="dateInput"
          placeholder="如 2026-01-21 12:00:00"
          clearable
          class="ts-input-row"
        />
        <el-input
          v-model="dateToTsResult"
          type="textarea"
          class="ts-result-textarea"
          :rows="3"
          readonly
          resize="none"
          placeholder="秒与毫秒时间戳"
        />
        <el-button size="small" text :disabled="!dateToTsResult" @click="copyValue(dateToTsResult)">复制结果</el-button>
      </div>

      <div class="card-section card-section-last">
        <div class="card-section-header">
          <span class="card-section-title">时间差计算</span>
          <div class="panel-header-right">
            <el-button size="small" class="btn-accent" @click="calcTimeDiff">计算相差</el-button>
            <el-button size="small" class="btn-outline" @click="diffTimeB = nowLocal">B 设为当前</el-button>
          </div>
        </div>
        <div class="ts-diff-grid">
          <div class="ts-field">
            <label>时间 A</label>
            <el-input v-model="diffTimeA" placeholder="2024-05-20 12:00:00" clearable />
          </div>
          <div class="ts-field">
            <label>时间 B</label>
            <el-input v-model="diffTimeB" placeholder="2024-06-21 15:30:45" clearable />
          </div>
        </div>
        <el-input
          v-model="timeDiffResult"
          type="textarea"
          class="ts-result-textarea ts-diff-result-textarea"
          :rows="6"
          readonly
          resize="none"
          placeholder="年月日时分秒差值"
        />
      </div>
    </div>
  </div>
</template>

<script setup>
const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone
import { useCryptCommon } from '@/composables/useCryptCommon'
import { useCryptTimestamp } from '@/composables/useCryptTimestamp'

const { copyValue } = useCryptCommon()
const {
  nowLocal,
  nowSec,
  nowMs,
  tsInput,
  tsUnit,
  tsToDateResult,
  dateInput,
  dateToTsResult,
  diffTimeA,
  diffTimeB,
  timeDiffResult,
  convertTsToDate,
  convertDateToTs,
  calcTimeDiff,
} = useCryptTimestamp()
</script>
