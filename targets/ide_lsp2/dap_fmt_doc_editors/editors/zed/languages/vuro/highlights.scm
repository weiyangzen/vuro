; SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
; Vuro v2.0 Tree-sitter highlight queries for Zed

[
  "module" "use" "pub" "mod" "struct" "enum" "trait" "impl" "where" "type"
  "fn" "async" "await" "scope" "let" "mut" "inout" "if" "else" "for" "in"
  "while" "match" "return" "lease" "effect" "pure" "io" "noalloc" "pre" "post"
] @keyword

(primitive_type) @type.builtin
(container_type) @type.builtin
(type_identifier) @type
(function_definition name: (identifier) @function)
(trait_definition name: (identifier) @type.interface)
(struct_definition name: (identifier) @type)
(attribute) @attribute
(doc_comment) @comment.doc
(line_comment) @comment
(block_comment) @comment
(number_literal) @number
(string_literal) @string
(boolean_literal) @boolean
