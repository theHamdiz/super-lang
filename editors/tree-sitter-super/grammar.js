/// <reference types="tree-sitter-cli/dsl" />
// @ts-check
// Practical highlighting grammar for Super (ambiguity-tolerant).
// Exposes enough structure for Zed/Neovim/Helix: types, metaprogramming, scopes.
// After editing: `cd editors/tree-sitter-super && npm run build` (needs tree-sitter-cli).

module.exports = grammar({
  name: 'super',

  // Whitespace only. Comments must NOT be extras: a multi-part `string` rule
  // would otherwise let `/\/\*…\*\//` fire between `"` and content, so a
  // literal `"/*"` eats the file until the next `*/` (e.g. inside `"*/*"`).
  extras: $ => [/\s/],

  // `src/scanner.c` finds `where`, since only a scanner sees that no line ends in front of it.
  externals: $ => [$._where, $._error_sentinel],

  word: $ => $.ident,

  rules: {
    source_file: $ => repeat($._token),

    // `///` documents the next declaration. A leading `////` is an ordinary comment
    // (higher precedence, so it wins the whole line).
    doc_comment: _ => token(prec(5, /\/\/\/[^\n]*/)),
    // `//!` documents the enclosing module or type.
    inner_doc_comment: _ => token(prec(5, /\/\/![^\n]*/)),
    // `/** … */` outer block doc. The first body character must not be `*` or `/`,
    // so `/***` and `/**/` stay ordinary block comments.
    doc_block: _ => token(prec(5, /\/\*\*[^/*][\s\S]*?\*\//)),
    inner_doc_block: _ => token(prec(6, /\/\*![\s\S]*?\*\//)),

    comment: _ => choice(
      token(prec(7, /\/\/\/\/[^\n]*/)),
      token(prec(1, /\/\/[^\n]*/)),
      token(prec(1, /\/\*[\s\S]*?\*\//)),
    ),

    meta_comment: _ => token(prec(6, choice(
      seq('//#', /.*/),
      seq('/*#', /[\s\S]*?/, '#*/'),
    ))),

    _token: $ => choice(
      $.meta_comment,
      $.doc_comment,
      $.inner_doc_comment,
      $.doc_block,
      $.inner_doc_block,
      $.comment,
      $.quote_expr,
      $.splice_expr,
      $.comptime_binding,
      $.raw_string,
      $.string,
      $.number,
      $.keyword,
      $.builtin_type,
      $.core_trait,
      $.export_marker,
      $.private_marker,
      $.mut_marker,
      $.goal_type,
      $._assignment,
      $.operator,
      $.punctuation,
      ':',
      '{', '}',
      '[', ']',
      '(', ')',
      $.ident,
    ),

    // `Month = i64 where 1 <= it && it <= 12`, also with a type of another module, `dates.Month`.
    // `where` is a keyword only here and an `ident` everywhere else.
    _assignment: $ => prec.right(seq(
      alias('=', $.operator),
      optional(seq($._name, optional($._more))),
    )),
    _more: $ => prec.right(seq($.punctuation, optional($._name), optional($._more))),
    _name: $ => prec.right(seq(
      choice($.ident, $.builtin_type),
      optional(alias($._where, $.keyword)),
    )),

    quote_expr: $ => prec(5, seq("'{", repeat($._token), '}')),
    splice_expr: $ => prec(5, seq('${', repeat($._token), '}')),

    comptime_binding: _ => token(prec(2, /#[A-Za-z_][A-Za-z0-9_]*/)),

    goal_type: _ => token(prec(3, '#goal_type')),

    keyword: _ => token(choice(
      'use', 'as', 'embed', 'test', 'state', 'when', 'select', 'ensure', 'else', 'for', 'each', 'while', 'loop',
      'break', 'continue', 'in',
      'return', 'fail', 'panic', 'or', 'err', 'if', 'await',
      'scope', 'spawn', 'parallel', 'par', 'chan', 'shared', 'after',
      'trait', 'type', 'Code',
      'true', 'false', 'none',
      'it', 'index',
    )),

    builtin_type: _ => token(prec(2, choice(
      'i8', 'i16', 'i32', 'i64', 'i128',
      'u8', 'u16', 'u32', 'u64',
      'f32', 'f64',
      'bool', 'str',
    ))),

    core_trait: _ => token(prec(2, choice(
      'Display', 'Debug', 'ToString', 'Eq', 'Ord', 'Hash', 'Clone', 'Copy',
      'Default', 'From', 'Into', 'AsRef', 'Borrow', 'Iter',
      'Add', 'Sub', 'Mul', 'Div', 'Rem', 'Neg', 'Not', 'Index', 'Error', 'Drop',
      'AssociativeReducer', 'Iterable', 'ParIterable',
    ))),

    export_marker: _ => token(prec(2, /\+[A-Za-z_][A-Za-z0-9_]*/)),
    private_marker: _ => token(prec(2, /\-[A-Za-z_][A-Za-z0-9_]*/)),
    mut_marker: _ => token(prec(2, /@[A-Za-z_][A-Za-z0-9_]*/)),

    operator: _ => token(choice(
      '=>', '..', '==', '!=', '<=', '>=',
      '+=', '-=', '*=', '/=', '%=', '&=', '|=', '^=', '<<=', '>>=', '>>>=',
      '&&', '||',
      '<<', '>>', '>>>',
      '&', '|', '^', '~',
      '+', '-', '*', '/', '%',
      '<', '>', '?', '!',
      '#', '$', '@',
    )),

    punctuation: _ => token(choice(',', ';', '|', '.')),

    ident: _ => /[A-Za-z_][A-Za-z0-9_]*/,

    // Decimal, hex, binary and octal with optional `_` separators (0x1_0000_0000, 1_024, 3.14).
    // Float form requires a digit after `.` so `0..len(xs)` stays Int / `..` / call.
    number: _ => token(choice(
      /0[xX][0-9a-fA-F](_?[0-9a-fA-F])*/,
      /0[bB][01](_?[01])*/,
      /0[oO][0-7](_?[0-7])*/,
      /\d(_?\d)*(\.\d(_?\d)*)?([eE][+-]?\d(_?\d)*)?/,
    )),

    // `r"…"`, `r#"…"#` and `r##"…"##`: no escapes, and quotes inside the last two.
    raw_string: _ => token(prec(3, choice(
      /r"[^"]*"/,
      /r#"([^"]|"+[^"#])*"+#/,
      /r##"([^"]|"("|#")*#?[^"#])*"("|#")*##/,
    ))),

    string: $ => seq(
      '"',
      repeat(choice(
        $.string_content,
        $.escape_sequence,
        $.invalid_escape,
        $.interpolation,
        $.brace,
      )),
      '"',
    ),

    string_content: _ => token.immediate(/[^"{\\]+/),
    escape_sequence: _ => token.immediate(/\\(?:[nrt0\\"'{}]|x[0-9a-fA-F]{2}|u\{[0-9a-fA-F]{1,6}\})/),
    invalid_escape: _ => token.immediate(/\\./),
    // A hole starts like an expression and closes on its line. Any other `{` is text, as in
    // `"{"` or `"{\"id\": {id}}"`, where only `{id}` is a hole.
    interpolation: _ => token.immediate(prec(1,
      /\{[A-Za-z_0-9(@#\[!$'\-]([^{}"\\\n]|\\[^\n]|\{([^{}"\\\n]|\\[^\n])*\})*\}/)),
    brace: _ => token.immediate('{'),
  },
});
