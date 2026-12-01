import type { Failure } from "@/kit/failure";

export type Invalid<Reason extends string, Detail extends object = {}> = Failure<"invalid", Reason> & Detail;
export type Missing<Reason extends string, Detail extends object = {}> = Failure<"missing", Reason> & Detail;
export type Conflict<Reason extends string, Detail extends object = {}> = Failure<"conflict", Reason> & Detail;
export type Exhausted<Reason extends string, Detail extends object = {}> = Failure<"exhausted", Reason> & Detail;
export type Forbidden<Reason extends string, Detail extends object = {}> = Failure<"forbidden", Reason> & Detail;
export type Unavailable<Reason extends string, Detail extends object = {}> = Failure<"unavailable", Reason> & Detail;

export type Rfc3339 = string;
