;; Test guest for the `php_semantic` capability: answers with
;; status "php" when the request JSON carries a `"php":` object, else
;; "no php". Build: wat2wasm php_context_guest.wat -o php_context_guest.wasm
(module
  (memory (export "memory") 2)
  (data (i32.const 16) "{\"api_version\":1,\"status\":\"php\"}")
  (data (i32.const 64) "{\"api_version\":1,\"status\":\"no php\"}")
  (data (i32.const 112) "\"php\":{")
  ;; Requests are written at 4096.
  (func (export "rustphp_alloc") (param $size i32) (result i32)
    (i32.const 4096))
  (func $has_php (param $ptr i32) (param $len i32) (result i32)
    (local $i i32) (local $j i32) (local $ok i32)
    (block $done
      (loop $scan
        (br_if $done (i32.gt_s (i32.add (local.get $i) (i32.const 7)) (local.get $len)))
        (local.set $ok (i32.const 1))
        (local.set $j (i32.const 0))
        (block $mismatch
          (loop $cmp
            (br_if $mismatch (i32.ge_u (local.get $j) (i32.const 7)))
            (if (i32.ne
                  (i32.load8_u (i32.add (i32.add (local.get $ptr) (local.get $i)) (local.get $j)))
                  (i32.load8_u (i32.add (i32.const 112) (local.get $j))))
              (then (local.set $ok (i32.const 0)) (br $mismatch)))
            (local.set $j (i32.add (local.get $j) (i32.const 1)))
            (br $cmp)))
        (if (local.get $ok) (then (return (i32.const 1))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $scan)))
    (i32.const 0))
  (func (export "rustphp_invoke") (param $ptr i32) (param $len i32) (result i64)
    (if (result i64) (call $has_php (local.get $ptr) (local.get $len))
      (then (i64.or (i64.shl (i64.const 16) (i64.const 32)) (i64.const 32)))
      (else (i64.or (i64.shl (i64.const 64) (i64.const 32)) (i64.const 35))))))
