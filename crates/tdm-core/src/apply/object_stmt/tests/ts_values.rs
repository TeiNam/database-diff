//! TS 탐침이 찍은 표 (/tmp/rust-core-t12/probe 의 gen.ts·risk.ts·os.ts — 스크립트는 TS 테스트·조사 원문 그대로, 값은 TS 하네스 결과)
/// create_routine 의 TS 결과: 루틴마다 canonicalJson, 또는 [오류 종류, 안내]
pub(super) type Outcome = Result<&'static [&'static str], [&'static str; 2]>;

/// shop 처음 상태에 create_routine(ddl, nbe) 을 부른 TS 결과
pub(super) const OS_DIRECT: &[(&str, bool, Outcome)] = &[
    (
        "CREATE PROCEDURE p_t() SELECT 1;\u{A0};",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"SELECT 1\",\"characteristics\":{},\"kind\":\"procedure\",\"name\":\"p_t\",\"params\":\"\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE PROCEDURE p_t() SELECT 1;\u{85};",
        false,
        Err([
            "ApplyFailure",
            "구분자 덩어리 하나에는 루틴 하나만 받습니다 — 루틴 뒤에 다른 문장이 이어져 있거나(DELIMITER 를 되돌리지 않았거나 '\\g' 를 썼습니다) 본문이 BEGIN … END 하나나 ';' 없는 문장 하나가 아니어서 MySQL 과 같게 루틴의 끝을 가를 수 없습니다 — td-export 로 다시 뽑아 올려 주세요",
        ]),
    ),
    (
        "CREATE PROCEDURE p_t() SELECT 1 ;\t;\n",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"SELECT 1\",\"characteristics\":{},\"kind\":\"procedure\",\"name\":\"p_t\",\"params\":\"\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE PROCEDURE p_t() SELECT 1; -- x\n;",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"SELECT 1; -- x\",\"characteristics\":{},\"kind\":\"procedure\",\"name\":\"p_t\",\"params\":\"\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE DEFINER=`root`@`localhost`\u{A0}FUNCTION\u{A0}IF\u{A0}NOT EXISTS f_n() RETURNS INT RETURN 1",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의를 읽을 수 없습니다: FUNCTION 또는 PROCEDURE 필요 (줄 1) (MySQL 1064)",
        ]),
    ),
    (
        "CREATE\u{3000}FUNCTION IF NOT EXISTS TAX(a INT) RETURNS INT RETURN a",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의를 읽을 수 없습니다: CREATE 필요 (줄 1) (MySQL 1064)",
        ]),
    ),
    (
        "CREATE FUNCTION f_k(a INT) RETURNS INT COMMENT 'c' SQL SECURITY INVOKER NOT DETERMINISTIC READS SQL DATA LANGUAGE SQL RETURN a",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"RETURN a\",\"characteristics\":{\"comment\":\"c\",\"dataAccess\":\"READS SQL DATA\",\"security\":\"INVOKER\"},\"kind\":\"function\",\"name\":\"f_k\",\"params\":\"a INT\",\"returns\":\"int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE FUNCTION\u{A0}`shop`\u{A0}.\u{A0}f_q() RETURNS INT RETURN 1",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의를 읽을 수 없습니다: FUNCTION 또는 PROCEDURE 필요 (줄 1) (MySQL 1064)",
        ]),
    ),
    (
        "CREATE FUNCTION `sh``op`.f_q() RETURNS INT RETURN 1",
        false,
        Err([
            "ApplyFailure",
            "다른 스키마 `sh`op` 의 객체는 바꿀 수 없습니다 — 이 버전은 스키마 `shop` 하나를 나타냅니다",
        ]),
    ),
    (
        "CREATE FUNCTION shöp.f_q() RETURNS INT RETURN 1",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의를 읽을 수 없습니다: '(' 필요 (줄 1) (MySQL 1064)",
        ]),
    ),
    (
        "CREATE FUNCTION SHOP.f_q() RETURNS INT RETURN 1",
        false,
        Err([
            "ApplyFailure",
            "다른 스키마 `SHOP` 의 객체는 바꿀 수 없습니다 — 이 버전은 스키마 `shop` 하나를 나타냅니다",
        ]),
    ),
    (
        "CREATE FUNCTION shop . f_q() RETURNS INT RETURN 1",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"RETURN 1\",\"characteristics\":{},\"kind\":\"function\",\"name\":\"f_q\",\"params\":\"\",\"returns\":\"int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE FUNCTION IF NOT EXISTS `shop`.`f``q`() RETURNS INT RETURN 1",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"RETURN 1\",\"characteristics\":{},\"kind\":\"function\",\"name\":\"f`q\",\"params\":\"\",\"returns\":\"int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE PROCEDURE p_e() COMMENT '😀' SELECT 1",
        false,
        Err([
            "ApplyFailure",
            "루틴 COMMENT에 4바이트 문자(이모지 등)가 있습니다 — MySQL 이 SHOW CREATE 에서 '?' 나 16진수로 바꿔 찍어 1차 지원 범위가 아닙니다 — td-export 로 다시 뽑아 올려 주세요",
        ]),
    ),
    (
        "CREATE FUNCTION f_b() RETURNS INT DETERMINISTIC COMMENT 'C:\\new' RETURN 1",
        true,
        Err([
            "ApplyFailure",
            "NO_BACKSLASH_ESCAPES 세션에서 백슬래시가 든 루틴 COMMENT 는 받을 수 없습니다 — td-export 로 다시 뽑아 올려 주세요",
        ]),
    ),
    (
        "CREATE PROCEDURE p_x() BEGIN /*!99999 SELECT 1; */ SELECT 2; END",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의 안의 실행 주석(/*!…*/)은 MySQL 이 표지를 지운 본문으로 저장해 1차 지원 범위가 아닙니다 (루틴을 통째로 감싼 꼴만 받습니다) — td-export 로 다시 뽑아 올려 주세요",
        ]),
    ),
    (
        "CREATE PROCEDURE p_y() SELECT 1 * / 2",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"SELECT 1 * / 2\",\"characteristics\":{},\"kind\":\"procedure\",\"name\":\"p_y\",\"params\":\"\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE PROCEDURE p_y() SELECT 1 */",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의 안의 실행 주석(/*!…*/)은 MySQL 이 표지를 지운 본문으로 저장해 1차 지원 범위가 아닙니다 (루틴을 통째로 감싼 꼴만 받습니다) — td-export 로 다시 뽑아 올려 주세요",
        ]),
    ),
    (
        "CREATE PROCEDURE p_z() SELECT 1 /* x /*! y */",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의 안의 실행 주석(/*!…*/)은 MySQL 이 표지를 지운 본문으로 저장해 1차 지원 범위가 아닙니다 (루틴을 통째로 감싼 꼴만 받습니다) — td-export 로 다시 뽑아 올려 주세요",
        ]),
    ),
    (
        "CREATE DEFINER=`root`@`localhost`\tFUNCTION\nIF  NOT\tEXISTS f_n() RETURNS INT RETURN 1",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"RETURN 1\",\"characteristics\":{},\"kind\":\"function\",\"name\":\"f_n\",\"params\":\"\",\"returns\":\"int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE\tfunction if not exists TAX(a INT) RETURNS INT RETURN a",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
    (
        "CREATE FUNCTION IF NOT EXISTS IF NOT EXISTS f_d() RETURNS INT RETURN 1",
        false,
        Err([
            "ApplyFailure",
            "루틴 정의를 읽을 수 없습니다: '(' 필요 (줄 1) (MySQL 1064)",
        ]),
    ),
    (
        "CREATE PROCEDURE `한글😀`() COMMENT '한글' SELECT '😀'",
        false,
        Ok(&[
            "{\"body\":\"BEGIN RETURN a * 0.1; END\",\"characteristics\":{\"comment\":\"세금 10%\",\"deterministic\":true},\"kind\":\"function\",\"name\":\"tax\",\"params\":\"a decimal(10,2)\",\"returns\":\"decimal(10,2)\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"BEGIN UPDATE orders SET status = 'paid' WHERE id = p_id; INSERT INTO order_audit(order_id) VALUES (p_id); END\",\"characteristics\":{\"dataAccess\":\"MODIFIES SQL DATA\"},\"kind\":\"procedure\",\"name\":\"mark_paid\",\"params\":\"IN p_id int\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
            "{\"body\":\"SELECT '😀'\",\"characteristics\":{\"comment\":\"한글\"},\"kind\":\"procedure\",\"name\":\"한글😀\",\"params\":\"\",\"sqlMode\":\"ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES,NO_ZERO_IN_DATE,NO_ZERO_DATE,ERROR_FOR_DIVISION_BY_ZERO,NO_ENGINE_SUBSTITUTION\"}",
        ]),
    ),
];
