/**
 * 搜索词是不是中文模组名。日文也用汉字，日文界面不能按中文改写。
 * 单独放一个文件：mod-search.ts 带着整张中文名表，要按需加载。
 */
export const isChineseModQuery = (query: string, locale: string) => locale !== "ja" && /\p{Script=Han}/u.test(query);
