# 行为计划
| TC-1 | FR-1、NFR-1、AC-1、AC-3、IF-1 | 本机 | 回显 | ["hello"] | {"stdout":"hello\n","exit":0,"ms":2000} | 内容或时延不符 |
| TC-2 | FR-2、NFR-1、AC-2、AC-3、IF-1 | 本机 | 缺参 | [] | {"stdout":"","exit":2,"ms":2000} | 空输出或错误码不符 |
## 需求覆盖矩阵
| FR-1 | TC-1 |
| FR-2 | TC-2 |
| NFR-1 | TC-1、TC-2 |
