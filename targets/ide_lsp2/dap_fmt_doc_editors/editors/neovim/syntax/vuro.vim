" SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
" Vim/Neovim syntax file for Vuro v2.0

if exists("b:current_syntax")
  finish
endif

syn keyword vuroKeyword module use pub mod struct enum trait impl where type fn async await scope
syn keyword vuroKeyword let mut inout extern host webidl wit as signal derived effect pure io noalloc
syn keyword vuroControl if else for in while match return lease pre post
syn keyword vuroBoolean true false some none ok err self Self
syn keyword vuroType u8 i8 u16 i16 u32 i32 u64 i64 f16 f32 f64 u8_clamped bool str void
syn keyword vuroContainer Table Pool Handle Slice SharedSlice Buffer Option Result Arena
syn match   vuroAttribute "@[A-Za-z_][A-Za-z0-9_]*"
syn match   vuroNumber "\<\(0x[0-9a-fA-F_]\+\|0b[01_]\+\|[0-9][0-9_]*\(\.[0-9_]\+\)\?\)\([uif][0-9_a-z]*\)\?\>"
syn region  vuroString start='"' skip='\\"' end='"'
syn match   vuroDocComment "//[/!].*$"
syn match   vuroComment "//.*$" contains=vuroDocComment
syn region  vuroBlockComment start="/\*" end="\*/" contains=vuroBlockComment

hi def link vuroKeyword Keyword
hi def link vuroControl Conditional
hi def link vuroBoolean Constant
hi def link vuroType Type
hi def link vuroContainer Structure
hi def link vuroAttribute PreProc
hi def link vuroNumber Number
hi def link vuroString String
hi def link vuroDocComment SpecialComment
hi def link vuroComment Comment
hi def link vuroBlockComment Comment

let b:current_syntax = "vuro"
