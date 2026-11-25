import {
  AgentProfile,
  AgentProfileInput,
  AgentProfilePatch,
  Approval,
  Artifact,
  ArtifactDetail,
  Model,
  PlatformSettings,
  PlatformSettingsPatch,
  Project,
  Provider,
  ProviderPatch,
  ProjectInput,
  Task,
  TaskInput,
  TaskPatch,
  WorkflowDefinition,
  WorkflowDefinitionInput,
  WorkflowRun,
  WorkflowRunCommand,
  WorkflowRunDetail,
} from './models';

export type ScenarioId = 'solo' | 'empty' | 'loading' | 'error';

export interface SimulationInfo {
  scenario: ScenarioId;
  scenarios: readonly ScenarioId[];
  selectScenario(id: ScenarioId): void;
}

/** Data-access boundary for the catalog and the explicitly scoped project workspaces. */
export abstract class SaioApi {
  abstract readonly simulation: SimulationInfo | null;

  abstract listAgentProfiles(projectId: string): Promise<AgentProfile[]>;
  abstract getAgentProfile(projectId: string, id: string): Promise<AgentProfile>;
  abstract createAgentProfile(projectId: string, input: AgentProfileInput): Promise<AgentProfile>;
  abstract updateAgentProfile(projectId: string, id: string, patch: AgentProfilePatch): Promise<AgentProfile>;
  abstract listWorkflowDefinitions(projectId: string): Promise<WorkflowDefinition[]>;
  abstract getWorkflowDefinition(projectId: string, id: string): Promise<WorkflowDefinition>;
  abstract createWorkflowDefinition(projectId: string, input: WorkflowDefinitionInput): Promise<WorkflowDefinition>;
  abstract saveWorkflowDefinition(projectId: string, id: string, input: WorkflowDefinitionInput): Promise<WorkflowDefinition>;
  abstract listProviders(projectId: string): Promise<Provider[]>;
  abstract getProvider(projectId: string, id: string): Promise<Provider>;
  abstract testProvider(projectId: string, id: string): Promise<Provider>;
  abstract updateProvider(projectId: string, id: string, patch: ProviderPatch): Promise<Provider>;
  abstract listModels(projectId: string): Promise<Model[]>;
  abstract listProjects(): Promise<Project[]>;
  abstract getProject(id: string): Promise<Project>;
  abstract createProject(input: ProjectInput): Promise<Project>;
  abstract listTasks(projectId: string): Promise<Task[]>;
  abstract getTask(projectId: string, id: string): Promise<Task>;
  abstract createTask(projectId: string, input: TaskInput): Promise<Task>;
  abstract updateTask(projectId: string, id: string, patch: TaskPatch): Promise<Task>;
  abstract syncTask(projectId: string, id: string): Promise<Task>;
  abstract startWorkflowRun(projectId: string, taskId: string): Promise<WorkflowRun>;
  abstract listApprovals(projectId: string, runId: string): Promise<Approval[]>;
  abstract approve(projectId: string, runId: string, id: string): Promise<Approval>;
  abstract reject(projectId: string, runId: string, id: string, reason: string | null): Promise<Approval>;
  abstract listWorkflowRuns(projectId: string): Promise<WorkflowRun[]>;
  abstract getWorkflowRun(projectId: string, id: string): Promise<WorkflowRunDetail>;
  abstract listArtifacts(projectId: string, runId: string): Promise<Artifact[]>;
  abstract getArtifact(projectId: string, runId: string, id: string): Promise<ArtifactDetail>;
  abstract getPlatformSettings(projectId: string): Promise<PlatformSettings>;
  abstract updatePlatformSettings(projectId: string, patch: PlatformSettingsPatch): Promise<PlatformSettings>;
  abstract controlWorkflowRun(projectId: string, id: string, command: WorkflowRunCommand): Promise<WorkflowRunDetail>;
}
