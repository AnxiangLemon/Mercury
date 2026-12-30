import type { HTMLAttributes } from 'vue'

// 项目用到的透传属性与原生事件，例如 ElInput 的 spellcheck 和 keyup。
// 保留 DOM 的参数类型，组件自定义事件仍需在 defineEmits 中声明。
declare module 'vue' {
  interface ComponentCustomProps extends Pick<HTMLAttributes,
    'title' | 'spellcheck' | 'onKeyup' | 'onMousedown' | 'onMouseleave' | 'onContextmenu'
  > {}
}
