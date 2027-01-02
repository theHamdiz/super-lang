// Finds the `where` of `Month = i64 where 1 <= it && it <= 12`. It has to stand in the line of
// the type: in the next line, `where = 1` is a variable. This file is written by hand; the
// others in `src/` are generated from `grammar.js`.
#include "tree_sitter/parser.h"

enum { WHERE, ERROR_SENTINEL };

void *tree_sitter_super_external_scanner_create(void) { return NULL; }
void tree_sitter_super_external_scanner_destroy(void *state) { (void)state; }
unsigned tree_sitter_super_external_scanner_serialize(void *state, char *buffer) {
    (void)state;
    (void)buffer;
    return 0;
}
void tree_sitter_super_external_scanner_deserialize(void *state, const char *buffer, unsigned length) {
    (void)state;
    (void)buffer;
    (void)length;
}

static bool in_name(int32_t c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_';
}

bool tree_sitter_super_external_scanner_scan(void *state, TSLexer *lexer, const bool *valid) {
    (void)state;
    // After a mistake every token counts as valid, also the one that no rule uses.
    if (!valid[WHERE] || valid[ERROR_SENTINEL]) return false;
    if (lexer->lookahead != ' ' && lexer->lookahead != '\t') return false;
    while (lexer->lookahead == ' ' || lexer->lookahead == '\t') lexer->advance(lexer, true);
    for (const char *c = "where"; *c; c++) {
        if (lexer->lookahead != *c) return false;
        lexer->advance(lexer, false);
    }
    if (in_name(lexer->lookahead)) return false;
    lexer->result_symbol = WHERE;
    return true;
}
