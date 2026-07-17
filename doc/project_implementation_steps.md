# AIPUB Agent: Phase-by-Phase Project Implementation Plan

AIPUB Agent is a Tauri-based desktop application designed to manage, enhance, and synchronize project-specific prompts and context across multiple AI IDEs (Claude Desktop, Cursor, Antigravity, etc.). This document outlines the step-by-step implementation plan to build, integrate, and verify this application.

---

## System Architecture Overview

```mermaid
graph TD
    subgraph Local Desktop
        TauriApp[Tauri Desktop App\nReact + Rust] <--> OS_Overlay[OS Overlay / Accessibility Layer\nAXUIElement / Windows UI Automation]
        OS_Overlay <--> IDEs[AI IDEs\nClaude Desktop / Cursor / Antigravity]
        TauriApp --> LocalDb[Local SQLite + Vector Db\nProject Prompts & Document Chunks]
    end

    subgraph Cloud Backend (AWS)
        TauriApp <--> Amplify[AWS Amplify Gen 2]
        Amplify <--> AppSync[GraphQL API\nAppSync]
        AppSync <--> DynamoDB[(DynamoDB\nProjects & Prompts)]
        AppSync <--> Bedrock[Amazon Bedrock\nClaude 3.5 / Embeddings]
    end
```

---

## Implementation Phases

### Phase 1: Foundation, AWS Amplify Backend, and Claude Desktop Integration

#### Objective

Establish the core Tauri application shell, configure the AWS Amplify backend with Amazon Bedrock access, and implement a proof-of-concept (PoC) overlay button above the Claude Desktop input field.

#### Detailed Steps

1. **Amplify Gen 2 Setup**:
   - Initialize Amplify Gen 2 in the project folder (`npx amplify init` / configuration).
   - Define the schema in `amplify/data/resource.ts`:
     ```typescript
     import { type ClientSchema, a, defineData } from '@aws-amplify/backend';

     const schema = a.schema({
       Project: a
         .model({
           id: a.id(),
           name: a.string().required(),
           description: a.string(),
           prompts: a.hasMany('Prompt', 'projectId'),
         })
         .authorization(allow => [allow.owner()]),

       Prompt: a
         .model({
           id: a.id(),
           projectId: a.id().required(),
           project: a.belongsTo('Project', 'projectId'),
           content: a.string().required(),
           enhancedContent: a.string(),
           ideUsed: a.string().required(), // "claude_desktop", "cursor", "antigravity"
         })
         .authorization(allow => [allow.owner()]),

       // Custom Query resolver to trigger Amazon Bedrock models
       enhancePrompt: a
         .query()
         .arguments({ prompt: a.string().required(), history: a.string() })
         .returns(a.string())
         .authorization(allow => [allow.authenticated()])
         .handler(a.handler.function('bedrockHandler')),
     });

     export type Schema = ClientSchema<typeof schema>;
     export const data = defineData({ schema });
     ```
   - Set up custom Lambda Function `bedrockHandler` to call Bedrock's Claude 3.5 Sonnet API.

2. **Tauri Project CRUD Dashboard**:
   - Build a clean React UI with a Sidebar showing created projects.
   - Main content panel showing the history of prompts submitted under the selected project.

3. **Claude Desktop Integration Layer**:
   _Technical Approach for the Input Field Popup Button:_
   Because Claude Desktop is a closed Electron application, we cannot inject JS directly. We must choose between two approaches:

   > [!TIP]
   > **Recommended Approach: Spotlight-Style Hotkey Overlay**
   > Instead of trying to inject HTML elements into Claude Desktop (which changes frequently and breaks), we configure Tauri to listen for a global hotkey (e.g., `Cmd+Opt+P`) when Claude Desktop is focused.
   >
   > This opens a micro-UI overlay panel exactly over the active window. The user selects the project, types or enhances the prompt there, and the Tauri Rust backend automatically focuses Claude Desktop and simulates keyboard injection (`Cmd+A` -> `Paste` -> `Enter`) to send the text.

   _If attempting a Direct Native Overlay:_
   - On macOS, use the `accessibility` and `core-graphics` crates in Rust.
   - Monitor the active window. When `Claude` is focused, locate the text area using the macOS Accessibility API (`AXUIElement` / `AXTextArea`).
   - Position a borderless, transparent, "always-on-top" Tauri window containing the project selection button directly above the coordinates of the text area.

4. **Prompt Capture Workflow**:
   - Once a project is selected, when the user submits a prompt, capture the text:
     - _If via Hotkey Overlay:_ Capture directly in the Tauri UI before injecting.
     - _If via Native Input:_ Intercept the Enter key or read the text from the Clipboard/Accessibility API and save it to the Amplify database under the active project.

---

### Phase 2: Prompt Enhancement & History Re-bootstrapping

#### Objective

Add AI-powered prompt enhancement using Bedrock and implement a history synchronization/summarization mechanism when a chat is deleted or restarted.

#### Detailed Steps

1. **Bedrock Prompt Enhancer**:
   - Create a dedicated Bedrock system prompt that takes the user's raw input prompt, along with the project's details, and enhances it.
   - Add a button in the Tauri popup/overlay: **"Enhance Prompt"**.
   - Clicking this calls the Bedrock Lambda, replaces the text in the input box, and highlights the enhancements.

2. **Context-Aware Enhancement**:
   - Send the last 3-5 prompts of the selected project as conversational context to Amazon Bedrock, ensuring that the enhancement preserves continuity and avoids repeating previous instructions.

3. **History Reset & Bootstrapping**:
   - **Problem**: When a user clears history or starts a new chat in Claude Desktop, the Claude model loses context of the project.
   - **Solution**:
     - Add a "Sync Project Context" or "Bootstrap Chat" action in the popup.
     - The desktop app uses Bedrock to compile a highly dense **Project State Summary** (goals, tech stack, choices made, next steps) from the project's historical prompts.
     - The desktop app automatically types/pastes this summary as the first message of the new chat, instantly aligning the new Claude session with the project state.

---

### Phase 3: Suggest Plugins, Skills, and Agent Configuration Files

#### Objective

Automate the creation of project-specific extension files, tools, and agent rules directly into the workspace.

#### Detailed Steps

1. **Plugin Recommendation Engine**:
   - Add an analyzer within the Tauri App that reviews project history.
   - Bedrock suggests suitable open-source or custom MCP plugins (e.g., git plugins, database tools) that would help the user achieve the project goals.

2. **Automated Skill Generation**:
   - Generate `SKILL.md` template files defining automated commands and steps.
   - Provide templates specifically tailored for **Antigravity CLI** and Claude Desktop MCP configurations.

3. **Automated Agent File Generation**:
   - Automatically write an `AGENT.md` (or `.cursorrules` / `.claudeprompt`) file into the user's project directory.
   - The file will contain project guidelines, naming conventions, and coding style constraints extracted from past prompts.

---

### Phase 4: Selective Context Retrieval (Local RAG & Token Reduction)

#### Objective

Enable file uploading (PDF, TXT, MD) and compress context to minimize Bedrock and Claude Desktop token usage.

#### Detailed Steps

1. **Local File Ingestion**:
   - Drag-and-drop file interface in the Tauri React dashboard.
   - Use Rust libraries (`pdf-extract`, `lopdf` or JavaScript frontend parsers) to extract raw text.

2. **Local Vector Database**:
   - Implement a lightweight local vector database inside the Tauri app:
     - Use SQLite with the `sqlite-vss` extension, or a pure client-side library like `voy` (WebAssembly vector search).
   - Generate embeddings using Bedrock's Titan Text Embeddings model and store chunks in the local DB.

3. **Selective Snippet Injection**:
   - When the user selects a project and types a prompt in the overlay/popup, the app searches the local vector DB for relevant chunks.
   - Instead of uploading the whole document, the app constructs a condensed context window:
     ```xml
     Relevant Context:
     [Source: design_spec.pdf]
     "Only the matching paragraph showing technical limits"

     User Prompt:
     "My enhanced prompt details..."
     ```
   - This keeps the prompt concise, reducing token consumption in Claude Desktop.

---

### Phase 5: Multi-IDE Synchronization & Unified Sharing

#### Objective

Generalize the integration layer to work seamlessly across Claude Desktop, Cursor, Antigravity, and VS Code.

#### Detailed Steps

1. **Generalized OS UI Automation**:
   - Abstract the accessibility hooks into a generic `IdeAutomationProvider` in Rust.
   - Support window detection and cursor positioning for:
     - Claude Desktop (Electron)
     - Cursor (VS Code Fork)
     - Antigravity (Advanced Agentic Coding Environment)
     - VS Code (Standard Electron wrapper)

2. **Cross-IDE Context Synchronizer**:
   - Save all project goals and active tasks inside Amplify.
   - When switching IDEs, the floating popup automatically loads the active project state.
   - If you worked in Claude Desktop, when you open Cursor, the cursor popup knows exactly what the last prompt was and suggests the logical next step.

---

## Technical Feasibility & Verification Plan

### Automated Verification

- **Rust Backend Tests**:
  - Test OS window detection functions mock-simulating active processes.
  - Test keyboard event simulations (`enigo` crate tests).
- **Backend Bedrock Integration Tests**:
  - Verification scripts using AWS Amplify local mockup to call Bedrock API endpoints.
- **Local SQLite Vector Tests**:
  - Benchmark embedding generation, text chunking, and similarity search.

### Manual Verification

1. Open Claude Desktop, verify the Tauri overlay spawns correctly relative to the text box.
2. Select a project, type a prompt, verify it is recorded in the Tauri project dashboard.
3. Test global hotkey trigger `Cmd+Opt+P` to verify instant search and injection.
4. Clear chat in Claude, click "Bootstrap Chat", verify the prompt history summary is pasted.
