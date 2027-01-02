# UNIM 자판 프로필 v7 스키마: 조합을 빼는 규칙 세트

2027-01-02. v1 의 `rule_sets` 는 조합을 더하거나 바꾸기만 했다. v7 은 세트를 켰을 때 조합을 빼는 `remove_combinations` 를 더한다. 나머지는 v5(본 자판)·v6(키패드 자판)과 같다.

```json
"rule_sets": {
  "strict_double_final": {
    "active": false,
    "remove_combinations": [
      { "first": "ᆨ", "second": "ᆨ" },
      { "first": "ᆺ", "second": "ᆺ" }
    ]
  }
}
```

- 항목은 `first`·`second` 다. 초성·중성·종성은 `combinations` 처럼 글자의 코드로 가린다. 종성은 U+11A8 대로 적는다.
- 켜진 세트의 `combinations` 를 모두 더한 뒤에 뺀다. 그래서 다른 세트가 더한 조합도 빠진다.
- 조합에 없는 짝은 무시한다.
- `schema_version` 이 7 보다 작은 파일에 쓰면 읽지 않는다.

더하는 세트(`double_final`, 기본 켜짐)로 하지 않은 까닭: 사용자 설정 `active_rule_sets` 는 켤 세트의 전체 목록이다. 이미 목록을 저장한 사용자에게 새 세트는 꺼진 것으로 읽혀, 되던 연타가 업데이트 뒤에 안 된다. 빼는 세트는 꺼진 것이 곧 전과 같은 동작이라 옮기는 작업이 필요 없다.
